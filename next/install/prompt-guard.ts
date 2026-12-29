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
    if (!visible(".MuiSnackbar-root")) return;
    await new Promise(resolve => setTimeout(resolve, 100));
  } while (performance.now() < end);
}

/** Read the identity of the rendered title and the editor in this window.
 * A pinned editor or a different pane cannot redirect a send. */
export function screen(): string | undefined {
  const phone = visible(mobile);
  const title = (phone ?? visible(desktop))?.dataset["renameKey"];
  if (!title) return;
  const id = phone ? visible("[data-workspace-session]")?.dataset["workspaceSession"]
    : visible("[data-cockpit-prompt-session]")?.dataset["cockpitPromptSession"];
  if (!id || (!phone && visible("[data-desktop-prompt-session]")?.dataset["desktopPromptSession"] !== id)) return;
  const transcript = visible(`[data-transcript-session="${CSS.escape(id)}"]`);
  if (!transcript) {
    // Code and Artifacts replace the reader. Both belong to the root
    // session. Require its selected tab and both prompt owners to agree,
    // with no other pane or visible conversation to disambiguate.
    if (phone || title !== id || visible(reader)) return;
    const panes = document.querySelectorAll("[data-desktop-stage-pane]");
    return panes.length === 1 && visible(work)?.closest("[data-desktop-stage-pane]") === panes[0]
      ? id : undefined;
  }
  if (title === id) return id;
  if (phone) return;
  // A fork opens inside its source tab. Require the selected child title
  // in the very pane displaying this transcript, even for identically named forks.
  const pane = transcript.closest("[data-desktop-stage-pane]");
  const tab = pane?.querySelector(`[data-inline-agent-tab="session:${CSS.escape(id)}"][aria-selected="true"]`);
  return tab?.getClientRects().length ? id : undefined;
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
    if (dismissed && target === dismissed) {
      tapped = dismissed;
      return;
    }
    reset();
    if (target instanceof Element && target.closest(send + ",[data-delivery-command]")) {
      const editor = visible("[data-mobile-primary-composer] textarea[data-mobile-native-textarea]");
      if (editor instanceof HTMLTextAreaElement && editor.value) sending = editor;
    }
  }, true);
  window.addEventListener("focusout", event => {
    const editor = event.target;
    if (editor === sending && sending && !sending.value) {
      dismissed = sending;
      sending = undefined;
      requestAnimationFrame(() => requestAnimationFrame(() => {
        if (dismissed === editor) reset();
      }));
    } else if (editor === tapped && tapped && event.relatedTarget === null) {
      queueMicrotask(() => {
        if (tapped === editor && tapped && document.activeElement === document.body &&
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
  author: (session: string, text: string | undefined, steer: boolean, ordinary: boolean) => void,
  canSteer: () => boolean,
): void {
  watchNextTap();
  // The original phone Stop button remains mounted and becomes disabled
  // at turn end. Dismiss only its own confirmation via the cancel action.
  new MutationObserver((changes) => {
    if (!changes.some(({ target }) => target instanceof HTMLButtonElement &&
        target.matches('button[aria-label="cancel"]:disabled') && target.getClientRects().length)) return;
    const dialog = visible('[role="dialog"]');
    if (!dialog?.textContent?.includes("Stop the running turn?")) return;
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
    const choice = target instanceof Element ? target.closest("[data-delivery-command]") : null;
    const editor = visible("[data-mobile-primary-composer] textarea[data-mobile-native-textarea]") ??
      visible("[data-mobile-primary-composer] [data-mobile-editor-area] [contenteditable=true]") ??
      visible("[data-desktop-region='prompt.composer'] [contenteditable=true]");
    // CodeMirror renders a window and replaces attachment tokens with widgets.
    // Read the backing document via the same tile as EditorView.findFromDOM.
    const content = editor as (HTMLElement & {
      cmTile?: { root?: { view?: { state: { doc: { toString(): string } } } } };
    }) | undefined;
    const text = editor instanceof HTMLTextAreaElement ? editor.value : content?.cmTile?.root?.view?.state.doc.toString();
    author(id, text?.trimEnd(), target instanceof Element &&
      !!target.closest('[data-delivery-command="steer"],[data-delivery-command="checkpoint"]'),
      event.isTrusted && (!choice || choice.getAttribute("data-delivery-command") === "next"));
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
    if (pressed !== undefined && (pressed === null || blocked(event) || pressed !== ready() || (starting && !starting.isConnected))) {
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
    if (now && event.detail === 0) capture(now, event);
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
      if (id) capture(id, event);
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
