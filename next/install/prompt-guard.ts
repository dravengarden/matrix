import { isTruthy } from "../gui/truth.ts";
const send = '[data-composer-action="send"],[data-mobile-primary-composer] button:is([aria-label="send" i],[aria-label="Choose delivery"],[aria-label="Enqueue message"])';
const reader = "[data-transcript-session]";
const work = '[data-cockpit-work-tabs] :is([data-ui-tab="review"],[data-ui-tab="artifacts"])[data-ui-active="true"] [role="tab"][aria-selected="true"]';
const mobile = '[data-rename-surface="title"]';
const desktop = '[data-desktop-tab][aria-selected="true"] [data-rename-surface="tab"]';

function visible(selector: string): HTMLElement | undefined {
  return [...document.querySelectorAll<HTMLElement>(selector)].find(el => el.getClientRects().length > 0);
}

// Mobile reuses an open Snackbar's original dismissal timer. Wait for the
// actual previous notice to clear, even when startup delayed its first paint.
export async function waitForNoticeSlot(): Promise<void> {
  const end = performance.now() + 6000;
  do {
    await new Promise(resolve => requestAnimationFrame(resolve));
    if (visible(".MuiSnackbar-root") == null) return;
    await new Promise(resolve => setTimeout(resolve, 100));
  } while (performance.now() < end);
}

/** Read the identity of the rendered title and the editor in this window.
 * A pinned editor or a different pane cannot redirect a send. */
export function screen(): string | undefined {
  const phone = visible(mobile);
  const title = (phone ?? visible(desktop))?.dataset["renameKey"];
  if ((title == null || title === "")) return;
  const id = phone != null ? visible("[data-workspace-session]")?.dataset["workspaceSession"]
    : visible("[data-cockpit-prompt-session]")?.dataset["cockpitPromptSession"];
  if ((id == null || id === "") || (phone == null && visible("[data-desktop-prompt-session]")?.dataset["desktopPromptSession"] !== id)) return;
  const transcript = visible(`[data-transcript-session="${CSS.escape(id)}"]`);
  if (transcript == null) {
    // Code and Artifacts replace the reader. Both belong to the root
    // session. Require its selected tab and both prompt owners to agree,
    // with no other pane or visible conversation to disambiguate.
    if (phone != null || title !== id || visible(reader) != null) return;
    const panes = document.querySelectorAll("[data-desktop-stage-pane]");
    return panes.length === 1 && visible(work)?.closest("[data-desktop-stage-pane]") === panes[0]
      ? id : undefined;
  }
  if (title === id) return id;
  if (phone != null) return;
  // A fork opens inside its source tab. Require the selected child title
  // in the very pane displaying this transcript, even for identically named forks.
  const pane = transcript.closest("[data-desktop-stage-pane]");
  const tab = pane?.querySelector(`[data-inline-agent-tab="session:${CSS.escape(id)}"][aria-selected="true"]`);
  return isTruthy(tab?.getClientRects().length) ? id : undefined;
}

// The phone composer dismisses the keyboard again on the next paint after
// Send. A new tap in the cleared editor owns focus over that late dismissal.
function watchNextTap(): void {
  let sending: HTMLTextAreaElement | undefined;
  let dismissed: HTMLTextAreaElement | undefined;
  let tapped: HTMLTextAreaElement | undefined;
  const reset = () => { sending = dismissed = tapped = undefined; };
  window.addEventListener("pagehide", reset);
  window.addEventListener("pointerdown", event => {
    const target = event.target;
    if (dismissed != null && target === dismissed) {
      tapped = dismissed;
      return;
    }
    reset();
    if (target instanceof Element && (target.closest(send + ",[data-delivery-command]")) != null) {
      const editor = visible("[data-mobile-primary-composer] textarea[data-mobile-native-textarea]");
      if (editor instanceof HTMLTextAreaElement && editor.value !== "") sending = editor;
    }
  }, true);
  window.addEventListener("focusout", event => {
    const editor = event.target;
    if (editor === sending && isTruthy(sending) && sending.value === "") {
      dismissed = sending;
      sending = undefined;
      requestAnimationFrame(() => requestAnimationFrame(() => {
        if (dismissed === editor) reset();
      }));
    } else if (editor === tapped && isTruthy(tapped) && event.relatedTarget === null) {
      queueMicrotask(() => {
        if (tapped === editor && isTruthy(tapped) && document.activeElement === document.body &&
            document.hasFocus() && tapped.isConnected) tapped.focus({ preventScroll: true });
      });
    }
  }, true);
}

// Only the installed shell sees elements. The adapter supplies a live
// permission check and receives the identity of the reader on each switch.
export function watchPrompt(
  ready: () => string | undefined,
  refused: () => void,
  change: () => void,
  select: () => void,
  author: (session: string, text: string | undefined, steer: boolean) => void,
  canSteer: () => boolean,
): void {
  watchNextTap();
  // The original phone Stop button remains mounted and becomes disabled
  // at turn end. Dismiss only its own confirmation via the cancel action.
  new MutationObserver((changes) => {
    if (!changes.some(({ target }) => target instanceof HTMLButtonElement &&
        target.matches('button[aria-label="cancel"]:disabled') && target.getClientRects().length > 0)) return;
    const dialog = visible('[role="dialog"]');
    if ((dialog?.textContent?.includes("Stop the running turn?")) !== true) return;
    [...dialog.querySelectorAll("button")].find(b => b.textContent?.startsWith("Keep running"))?.click();
  }).observe(document.body, { attributes: true, attributeFilter: ["disabled"], subtree: true });
  const relevant = [reader, mobile, desktop, send, "[data-desktop-stage-pane]", "[data-ui-tab]", "[data-inline-agent-tab]", "[data-cockpit-prompt-session]", "[data-desktop-prompt-session]"].join(",");
  const touches = (node: Node) => node instanceof Element &&
    (node.matches(relevant) || node.querySelector(relevant) !== null);
  // Do not measure layout for streaming text or unrelated UI changes.
  new MutationObserver(changes => {
    if (changes.some(item => item.type === "attributes" ||
        [...item.addedNodes, ...item.removedNodes].some(touches))) change();
  }).observe(document.body, { subtree: true, childList: true, attributes: true,
    attributeFilter: ["data-inline-agent-tab", "data-rename-key", "data-transcript-session", "aria-selected",
      "data-desktop-prompt-session", "data-cockpit-prompt-session", "data-workspace-session"] });
  window.addEventListener("resize", change);
  window.addEventListener("pageshow", change);
  const action = (event: Event) => event.target instanceof Element &&
    event.target.closest(send + ",[data-delivery-command]") !== null;
  // Without a live turn the old page can persist Steer as a normal
  // offline queue entry. Leave the text in its editor before that happens.
  const blocked = (event: Event) => event.target instanceof Element &&
    event.target.closest('[data-delivery-command="steer"],[data-delivery-command="checkpoint"]') !== null &&
    !canSteer();
  // An offline adapter line cannot emit a notice. Let the page that owns
  // the queue show the same local refusal as the queue boundary.
  function refuse(event: Event): void {
    if (blocked(event) && !window.dispatchEvent(new Event("matrix-steer-refused", { cancelable: true }))) return;
    refused();
  }
  function capture(id: string, event: Event): void {
    const target = event.target;
    const editor = visible("[data-mobile-primary-composer] textarea[data-mobile-native-textarea]") ??
      visible("[data-mobile-primary-composer] [data-mobile-editor-area] [contenteditable=true]") ??
      visible("[data-desktop-region='prompt.composer'] [contenteditable=true]");
    // CodeMirror renders a window and replaces attachment tokens with widgets.
    // Read the backing document via the same tile as EditorView.findFromDOM.
    let doc:unknown=editor;
    for(const field of ["cmTile","root","view","state","doc"]) {
      doc=typeof doc==="object"&&doc!==null?Reflect.get(doc,field):undefined;
    }
    const render:unknown=typeof doc==="object"&&doc!==null?Reflect.get(doc,"toString"):undefined;
    const text=editor instanceof HTMLTextAreaElement?editor.value:
      typeof render==="function"?String(Reflect.apply(render,doc,[])):undefined;
    author(id, text?.trimEnd(), target instanceof Element &&
      isTruthy(target.closest('[data-delivery-command="steer"],[data-delivery-command="checkpoint"]')));
  }
  let starting: Element | null = null;
  let pressed: string | null | undefined;
  window.addEventListener("pointerdown", event => {
    starting = event.target instanceof Element ? event.target.closest('button[aria-label="Enqueue message"]') : null;
    pressed = blocked(event) ? null : action(event) ? ready() ?? null : undefined;
    if (pressed === null) { stop(event); refuse(event); }
    else if (pressed !== undefined) capture(pressed, event);
  }, true);
  // Mobile commits on pointerup, before a click is synthesized.
  window.addEventListener("pointerup", event => {
    // The phone replaces Enqueue with Send as startup finishes. WebKit
    // delivers the release to the new button and drops the click entirely.
    if (pressed !== undefined && (pressed === null || blocked(event) || pressed !== ready() || (starting != null && !starting.isConnected))) {
      stop(event);
      if (pressed !== null) refuse(event);
      pressed = null;
    }
  }, true);
  window.addEventListener("click", event => {
    if (event.target instanceof Element &&
      event.target.closest('[data-desktop-item^="n-"],[data-desktop-tab^="n-"]') !== null) select();
    const before = pressed;
    pressed = undefined;
    if (!action(event)) return;
    const now = blocked(event) ? undefined : ready();
    if ((now != null && now !== "") && event.detail === 0) capture(now, event);
    if (now === undefined || (event.detail !== 0 && before !== undefined && before !== now)) {
      stop(event);
      if (before !== null) refuse(event);
    }
  }, true);
  window.addEventListener("keydown", event => {
    if (blocked(event) && ["Enter", " ", "l"].includes(event.key)) {
      stop(event);
      return refuse(event);
    }
    if (((event.ctrlKey || event.metaKey) && event.key === "Enter") ||
        (action(event) && (event.key === "Enter" || event.key === "l"))) {
      const id = ready();
      if ((id != null && id !== "")) capture(id, event);
    }
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter" &&
      ready() === undefined && document.querySelector(send) !== null &&
      !(event.target instanceof Element && event.target.closest('[role="dialog"]') !== null)) {
      stop(event);
      refuse(event);
    }
  }, true);
}

const guarded = new WeakSet<HTMLElement>();

export function guardSend(blocked: boolean): void {
  for (const button of document.querySelectorAll<HTMLElement>(send)) {
    if (blocked && !button.inert && !button.hasAttribute("aria-disabled")) {
      guarded.add(button);
      // Keep the disabled button hit-testable so a tap can explain the refusal.
      button.setAttribute("aria-disabled", "true");
    } else if (!blocked && guarded.delete(button)) {
      button.removeAttribute("aria-disabled");
    }
  }
}

function stop(event: Event): void {
  event.preventDefault();
  event.stopImmediatePropagation();
}

// A local row has no HTTP delete. Keep the original confirmation dialog
// and interpose only on its final action. Never infer a number from prose.
export function guardPending(close: (session:string,id:string) => Promise<boolean> | undefined): void {
  let target: {session:string;id:string} | undefined;
  const replay = new WeakSet<Event>();
  let busy = false;
  function capture(e: Event): void {
    if (replay.has(e) || !(e.target instanceof Element)) return;
    const button = e.target.closest("button");
    const key = e instanceof KeyboardEvent ? e.key.toLowerCase() : "";
    const row = e.target.closest<HTMLElement>("[data-desktop-item],[data-desktop-held-message]");
    const id = row?.dataset["desktopHeldMessage"] ?? row?.dataset["desktopItem"]?.match(/^opt-(.+)$/u)?.[1];
    const session = row?.closest<HTMLElement>("[data-desktop-held-session]")?.dataset["desktopHeldSession"] ?? screen();
    const label = button?.getAttribute("aria-label") ?? button?.textContent?.trim() ?? "";
    const action = button?.dataset["desktopItemAction"];
    if (key === "escape") { target = undefined; return; }
    const dialog = visible("[data-ui-interrupt-confirm]")?.closest('[role="dialog"]');
    if (dialog == null && (key === "x" || action === "remove" || /^Discard/u.test(label))) {
      target = (session != null && session !== "") && (id != null && id !== "") ? {session,id} : undefined;
      return;
    }
    const confirm = dialog != null && target != null && (key === "x" || (e instanceof KeyboardEvent && key === "enter" &&
      (e.metaKey || e.ctrlKey)) || (key === "" && button != null && dialog.contains(button) && /^(Remove|Discard)/u.test(label)));
    const local = confirm === true ? target : (id != null && id !== "") && (session != null && session !== "") && key === "" && (action === "return" || action === "edit" ||
      /^(Return to drafts|Save as draft)/u.test(label)) ? {session,id} : undefined;
    if (local == null) return;
    if (busy) return stop(e);
    const check = close(local.session,local.id);
    if (check == null) return;
    stop(e);
    busy = true;
    const source = e.target;
    void check.then(closed => {
      if (!closed || !source.isConnected || (confirm === true ? target !== local || dialog?.isConnected !== true : row?.contains(source) !== true)) return;
      const copy = e instanceof KeyboardEvent ? new KeyboardEvent(e.type,e) : new MouseEvent("click",{bubbles:true,cancelable:true});
      replay.add(copy);
      source.dispatchEvent(copy);
    }).catch(() => undefined).finally(() => { busy=false; });
  }
  window.addEventListener("click",capture,true);
  window.addEventListener("keydown",capture,true);
}

/** Give the page a paint after it replaces the loading view. A hidden tab
 * or an empty, unmounted reader must never keep the list waiting. */
export function conversationPaint(session: string, signal: AbortSignal): Promise<void> {
  if (document.hidden || signal.aborted) return Promise.resolve();
  return new Promise(resolve => {
    const selector = `[data-transcript-session="${CSS.escape(session)}"]`;
    const done = () => {
      cancelAnimationFrame(frame);
      clearTimeout(limit);
      resolve();
    };
    const check = () => {
      const pane = document.querySelector(selector);
      if (signal.aborted || document.hidden) return done();
      frame = requestAnimationFrame(pane?.querySelector("[data-transcript-loading-fill]") != null ? check : done);
    };
    const limit = setTimeout(done, 500);
    let frame = requestAnimationFrame(check);
  });
}
