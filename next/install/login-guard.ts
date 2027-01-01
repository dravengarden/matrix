import { isTruthy } from "../gui/truth.ts";
// The original dialog opens the sign-in page in a Machine browser. For an
// account without one it shows the address as one raw text. These steps stand
// in front of that text. Only this panel is added: the text stays the page's
// own element and leaves with it when the attempt ends. The address is read
// from there on a press, never kept, stored, logged or opened on this device.
const PANEL = "[data-subscription-authorization]";
const STEPS = "data-sign-in-steps";
const DEVICE = "\nDevice code ";

const CSS = `
  ${PANEL}:not(:has(> button)):has(> code) > .MuiTypography-body2,
  ${PANEL}:has(> [${STEPS}]) > [data-link-browser-unavailable],
  ${PANEL}:has(> [${STEPS}]) > .MuiTypography-caption,
  ${PANEL}:has(> [${STEPS}]) > code { display: none }
  ${PANEL} > code {
    white-space: pre-wrap; overflow-wrap: anywhere; user-select: all; -webkit-user-select: all;
  }
  ${PANEL}:has(> [${STEPS}="full"]) > code {
    display: block; max-height: 9.5em; overflow-y: auto; padding: 8px 10px; border-radius: 8px;
    border: 1px solid var(--mui-palette-divider, currentColor); font-size: 12px; line-height: 1.5;
  }
  [${STEPS}] { font-size: 14px; line-height: 1.45 }
  [${STEPS}] ol { margin: 0; padding-inline-start: 1.5em; display: grid; gap: 14px }
  [${STEPS}] p { margin: 0 }
  [${STEPS}] .place { margin-top: 4px; overflow-wrap: anywhere }
  [${STEPS}] .place > * { font-weight: 600; user-select: all; -webkit-user-select: all }
  [${STEPS}] .code { font: 600 18px/1.6 ui-monospace, monospace; letter-spacing: .04em }
  [${STEPS}] .row { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 8px }
  [${STEPS}] button {
    font: inherit; font-weight: 600; min-height: 36px; padding: 6px 14px; border-radius: 8px; cursor: pointer;
    border: 1px solid var(--mui-palette-primary-main, currentColor);
    background: none; color: var(--mui-palette-primary-main, inherit); touch-action: manipulation;
  }
  [${STEPS}] button.main {
    background: var(--mui-palette-primary-main, transparent); color: var(--mui-palette-primary-contrastText, inherit);
  }
  [${STEPS}] button.more { border-color: transparent; padding-inline: 8px }
  [${STEPS}] button:focus-visible { outline: 2px solid currentColor; outline-offset: 2px }
  [${STEPS}] .main:focus-visible { outline-color: var(--mui-palette-primary-main, currentColor) }
  [${STEPS}] [role=status] { margin-top: 6px; font-weight: 600 }
  [${STEPS}] [role=status]:empty { display: none }
  [${STEPS}] .why { margin-top: 14px; font-size: 13px; color: var(--mui-palette-text-secondary, inherit) }
  @media (pointer: coarse) { [${STEPS}] button { min-height: 44px } }
`;

function element<K extends keyof HTMLElementTagNameMap>(
  name: K, text = "", className = "", ...inside: Node[]
): HTMLElementTagNameMap[K] {
  const made = document.createElement(name);
  if (text !== "") made.textContent = text;
  if (className !== "") made.className = className;
  made.append(...inside);
  return made;
}

function select(shown: Element): void {
  const range = document.createRange();
  range.selectNodeContents(shown);
  const selection = getSelection();
  selection?.removeAllRanges();
  selection?.addRange(range);
  shown.scrollIntoView({ block: "nearest" });
}

/** True once the text is on the clipboard. Otherwise it stays selected. */
async function copy(shown: Element, text: string, reveal: () => void): Promise<boolean> {
  try {
    // First and without any wait before it: Safari allows it only in the press.
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    // Refused, or not offered at all. The reason could name the text.
  }
  if (!shown.isConnected) return false;
  reveal();
  select(shown);
  try {
    // eslint-disable-next-line @typescript-eslint/no-deprecated -- the only way left without the Clipboard API
    return document.execCommand("copy");
  } catch {
    return false;
  }
}

function dress(code: Element): void {
  const text = code.textContent;
  const cut = text.indexOf(DEVICE);
  const device = cut < 0 ? undefined : text.slice(cut + DEVICE.length);
  let url: URL;
  try {
    url = new URL(cut < 0 ? text : text.slice(0, cut));
  } catch {
    return; // The raw text stays, as before.
  }
  const steps = element("div");
  steps.setAttribute(STEPS, "");
  const said = (): HTMLParagraphElement => {
    const line = element("p");
    line.setAttribute("role", "status");
    return line;
  };
  const press = (label: string, className: string, act: () => void): HTMLButtonElement => {
    const button = element("button", label, className);
    button.type = "button";
    button.addEventListener("click", act);
    return button;
  };
  const copying = (what: "address" | "code", status: Element, className: string, shown: () => Element, value: () => string, reveal: () => void) =>
    press("Copy " + what, className, () => {
      status.textContent = "";
      void copy(shown(), value(), reveal).then((done) => {
        if (!steps.isConnected) return;
        status.textContent = done
          ? (what === "address" ? "Address" : "Code") + " copied."
          : `This browser did not allow copying. The whole ${what} is selected: copy it by hand.`;
      }).catch(error=>globalThis.reportError(error));
    });

  const provider = url.hostname === "accounts.google.com" ? "Google" : "OpenAI";
  // An address without parameters is short and complete as it is.
  const short = device !== undefined;
  const place = element("strong", short ? url.href : url.host);
  const more = press("Show full address", "more", () => { show(steps.getAttribute(STEPS) !== "full"); });
  more.setAttribute("aria-expanded", "false");
  function show(full: boolean): void {
    steps.setAttribute(STEPS, full ? "full" : "");
    more.textContent = full ? "Hide full address" : "Show full address";
    more.setAttribute("aria-expanded", String(full));
  }
  const addressSaid = said();
  const address = copying("address", addressSaid, "main", () => short ? place : code,
    () => short ? url.href : code.textContent, () => { if (!short) show(true); });
  const list = element("ol", "", "",
    element("li", "", "",
      element("p", "Copy the address of the sign-in page."),
      element("p", provider + " sign-in page, ", "place", place),
      element("div", "", "row", address, ...(short ? [] : [more])),
      addressSaid,
    ),
    element("li", "Open it in a browser on the Machine named above, for example this account’s browser in the old Matrix. Sign in to the account of this card."),
  );
  if (device === undefined)
    list.append(element("li", "Copy the code that the page shows. Paste it here and press Continue."));
  else {
    const shown = element("strong", device);
    const codeSaid = said();
    list.append(element("li", "", "",
      element("p", "Enter this code on that page. This window then goes on by itself."),
      element("p", "", "place code", shown),
      element("div", "", "row", copying("code", codeSaid, "", () => shown, () => device, () => undefined)),
      codeSaid,
    ));
  }
  steps.append(list, element("p",
    "Matrix does not open it on this device: the sign-in must come from the Machine’s network.", "why"));
  code.before(steps);
  if (code.parentElement != null) keepPress(code.parentElement);
}

// The page checks the attempt every two seconds and greys Continue meanwhile.
// On a slow line most presses met the grey button and nothing was sent. Such a
// press is made once, on the page's own button, as soon as the check is over.
function keepPress(panel: HTMLElement): void {
  let waiting = false;
  panel.addEventListener("click", (event) => {
    const field = panel.querySelector<HTMLInputElement>("input[type=password]");
    if (waiting || !event.isTrusted || !isTruthy(field?.value.trim()) || field.disabled) return;
    // Disabled controls can pass the click to their parent. Only replay the
    // authorization action, never a different button at the same position.
    const button = [...panel.querySelectorAll<HTMLButtonElement>("button:disabled")].find((candidate) => {
      const box = candidate.getBoundingClientRect();
      return event.clientX >= box.left && event.clientX <= box.right && event.clientY >= box.top && event.clientY <= box.bottom;
    });
    if (button == null) return;
    const isContinue = () => (button.getAttribute("aria-label") ?? button.textContent).trim() === "Continue";
    const send = isContinue();
    const code = field.value;
    waiting = true;
    const note = element("p", send ? "Sending after the running check…" : "Checking sign-in… Try again when the check finishes.");
    note.setAttribute("role", "status");
    button.after(note);
    const end = (): void => {
      waiting = false;
      observer.disconnect();
      field.removeEventListener("input", end);
      clearTimeout(limit);
      note.remove();
    };
    const observer = new MutationObserver(() => {
      if (!panel.isConnected || !panel.contains(button) || !panel.contains(field) || field.value !== code) end();
      else if (!button.disabled) {
        end();
        if (send && isContinue() && !field.disabled) button.click();
      }
    });
    const limit = setTimeout(end, 20_000);
    observer.observe(panel, { attributes: true, subtree: true, attributeFilter: ["disabled"] });
    field.addEventListener("input", end, { once: true });
  });
}

let styled = false;
let watching: MutationObserver | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
/** Called while an attempt has an address. The page draws it a moment later,
 * and again when its window is reopened. Nothing is watched afterwards. */
export function showLoginSteps(): void {
  if (!styled) {
    styled = true;
    document.head.append(element("style", CSS));
  }
  const look = (): void => {
    for (const code of document.querySelectorAll(PANEL + " > code"))
      if ((code.parentElement?.querySelector(`:scope > [${STEPS}]`)) == null) dress(code);
  };
  if (watching == null) {
    watching = new MutationObserver(look);
    watching.observe(document.body, { childList: true, subtree: true });
  }
  clearTimeout(timer);
  timer = setTimeout(() => {
    watching?.disconnect();
    watching = undefined;
  }, 10_000);
  look();
}
