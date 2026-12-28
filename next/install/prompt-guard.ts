const send = '[data-composer-action="send"],[data-mobile-primary-composer] button:is([aria-label="send" i],[aria-label="Choose delivery"],[aria-label="Enqueue message"])';
const reader = "[data-transcript-session]";
const mobile = '[data-rename-surface="title"]';
const desktop = '[data-desktop-tab][aria-selected="true"] [data-rename-surface="tab"]';

function visible(selector: string): HTMLElement | undefined {
  return [...document.querySelectorAll<HTMLElement>(selector)].find(el => el.getClientRects().length > 0);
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
  if (!transcript) return;
  if (title === id) return id;
  if (phone) return;
  // A fork opens inside its source tab. Require the selected child title
  // in the very pane displaying this transcript, even for identically named forks.
  const pane = transcript.closest("[data-desktop-stage-pane]");
  const tab = pane?.querySelector(`[data-inline-agent-tab="session:${CSS.escape(id)}"][aria-selected="true"]`);
  return tab?.getClientRects().length ? id : undefined;
}

// Only the installed shell sees elements. The adapter supplies a live
// permission check and receives the identity of the reader on each switch.
export function watchPrompt(
  ready: () => string | undefined,
  change: () => void,
  select: () => void,
  author: (session: string, text: string) => void,
): void {
  const relevant = [reader, mobile, desktop, send, "[data-inline-agent-tab]", "[data-cockpit-prompt-session]", "[data-desktop-prompt-session]"].join(",");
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
  function capture(id: string): void {
    const editor = visible("textarea[data-mobile-native-textarea]") ??
      visible("[data-desktop-region='prompt.composer'] [contenteditable=true]");
    const text = editor instanceof HTMLTextAreaElement ? editor.value : editor?.textContent;
    if (text) author(id, text);
  }
  let pressed: string | null | undefined;
  window.addEventListener("pointerdown", event => {
    pressed = action(event) ? ready() ?? null : undefined;
    if (pressed === null) stop(event);
    else if (pressed !== undefined) capture(pressed);
  }, true);
  // Mobile commits on pointerup, before a click is synthesized.
  window.addEventListener("pointerup", event => {
    if (pressed !== undefined && (pressed === null || pressed !== ready())) stop(event);
  }, true);
  window.addEventListener("click", event => {
    if (event.target instanceof Element &&
      event.target.closest('[data-desktop-item^="n-"],[data-desktop-tab^="n-"]') !== null) select();
    const before = pressed;
    pressed = undefined;
    if (!action(event)) return;
    const now = ready();
    if (now === undefined || (event.detail !== 0 && before !== undefined && before !== now)) stop(event);
  }, true);
  window.addEventListener("keydown", event => {
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
      const id = ready();
      if (id) capture(id);
    }
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter" &&
      ready() === undefined && document.querySelector(send) !== null &&
      !(event.target instanceof Element && event.target.closest('[role="dialog"]') !== null)) stop(event);
  }, true);
}

const guarded = new WeakSet<HTMLElement>();

export function guardSend(blocked: boolean): void {
  for (const button of document.querySelectorAll<HTMLElement>(send)) {
    if (blocked && !button.inert && !button.hasAttribute("aria-disabled")) {
      guarded.add(button);
      button.inert = true;
      button.setAttribute("aria-disabled", "true");
    } else if (!blocked && guarded.delete(button)) {
      button.inert = false;
      button.removeAttribute("aria-disabled");
    }
  }
}

function stop(event: Event): void {
  event.preventDefault();
  event.stopImmediatePropagation();
}
