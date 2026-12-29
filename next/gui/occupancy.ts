// Worker transitions and settings navigation can overlap a slow snapshot.
// Read once more after the in-flight request instead of racing two answers.
export function followMachines(
  signal: AbortSignal,
  enabled: () => boolean,
  read: (signal: AbortSignal) => Promise<unknown>,
  publish: (rows: unknown) => void,
): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pending = false;
  let again = false;
  let retry = 0;
  const refresh = () => {
    clearTimeout(timer);
    if (signal.aborted || !enabled()) return;
    if (pending) {
      again = true;
      return;
    }
    pending = true;
    void read(AbortSignal.any([signal, AbortSignal.timeout(10000)])).catch(() => undefined).then(rows => {
      pending = false;
      if (signal.aborted || !enabled()) return;
      retry = rows === undefined ? Math.min(60000, retry * 2 || 4000) : 0;
      if (!again || !rows) publish(rows);
      // Reconcile changes outside this person's session list, too.
      timer = setTimeout(refresh, again ? 0 : retry || 30000);
      again = false;
    });
  };
  if (signal.aborted || !enabled()) return refresh;
  signal.addEventListener("abort", () => clearTimeout(timer), { once: true });
  const section = '[data-settings-section="6"]';
  const selected = section + '[aria-current="page"]';
  let navigation = 0;
  // A restored selection or a keyboard shortcut can open Machines without
  // clicking the section. A subsequent click supersedes that pending check.
  const checkSelection = () => {
    const turn = ++navigation;
    requestAnimationFrame(() => {
      if (turn === navigation && document.querySelector(selected)) refresh();
    });
  };
  document.addEventListener("click", event => {
    if (!(event.target instanceof Element)) return;
    if (event.target.closest('[data-mobile-settings-route="machines"],' + section)) {
      navigation++;
      refresh();
    } else if (event.target.closest("[data-desktop-global-action=settings]")) checkSelection();
  }, { signal, capture: true });
  window.addEventListener("keydown", event => {
    if (event.target instanceof Element && event.target.closest("[data-modal-pane]") &&
        document.querySelector(section) && !document.querySelector(selected)) checkSelection();
  }, { signal, capture: true });
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refresh();
  }, { signal });
  refresh();
  return refresh;
}
