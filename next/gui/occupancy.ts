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
  // Desktop keyboard navigation selects a section without a click.
  if (signal.aborted || !enabled()) return refresh;
  const selected = '[data-settings-section="6"][aria-current="page"]';
  const navigation = new MutationObserver(changes => {
    if (changes.some(change => change.target instanceof Element && change.target.matches(selected))) refresh();
  });
  navigation.observe(document, { subtree: true, attributes: true, attributeFilter: ["aria-current"] });
  signal.addEventListener("abort", () => {
    clearTimeout(timer);
    navigation.disconnect();
  }, { once: true });
  document.addEventListener("click", event => {
    if (!(event.target instanceof Element)) return;
    if (event.target.closest('[data-mobile-settings-route="machines"]')) refresh();
    if (event.target.closest("[data-desktop-global-action=settings]"))
      requestAnimationFrame(() => { if (document.querySelector(selected)) refresh(); });
  }, { signal, capture: true });
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refresh();
  }, { signal });
  refresh();
  return refresh;
}
