// Says that the page is connecting once that takes longer than a moment. The
// GUI's own notice comes much later, after several failed attempts, and then
// takes the place of this one.
const AFTER_MS = 3000;

let timer: ReturnType<typeof setTimeout> | undefined;
let notice: HTMLElement | undefined;

function show(): void {
  if (typeof document === "undefined") return;
  // Timers of a hidden page end late. Count anew when a person looks at it.
  if (document.hidden) {
    document.addEventListener("visibilitychange", again, { once: true });
    return;
  }
  const style = document.createElement("style");
  style.textContent =
    "[data-service-connecting]{position:fixed;z-index:10000;left:50%;transform:translateX(-50%);" +
    "top:calc(var(--cowboy-system-top-clearance,0px) + 8px);padding:8px 16px;border-radius:999px;" +
    "background:#424f52;color:#fff;font:600 13px system-ui,sans-serif;pointer-events:none}" +
    "html:has([data-mobile-sync-pill],[data-desktop-connection-notice]) [data-service-connecting]" +
    "{display:none}";
  notice = document.createElement("div");
  notice.dataset["serviceConnecting"] = "";
  notice.setAttribute("role", "status");
  notice.append(style, "Connecting to Matrix…");
  document.body.append(notice);
}
function again(): void {
  if (timer !== undefined) timer = setTimeout(show, AFTER_MS);
}

/** The page has no live list. Further attempts do not start the time again. */
export function connecting(): void {
  timer ??= setTimeout(show, AFTER_MS);
}
/** The live list is there, or the page asks for something else. */
export function settled(): void {
  clearTimeout(timer);
  timer = undefined;
  notice?.remove();
  notice = undefined;
}
