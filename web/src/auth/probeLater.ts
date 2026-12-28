/** Runs `probe` after the wait, or at once when a person comes back to the app
 * or the network returns. Gives the way to call it off. */
export function probeLater(probe: () => void, waitMs: number): () => void {
  const events = new AbortController();
  const run = (): void => {
    if (events.signal.aborted) return;
    stop();
    probe();
  };
  const timer = globalThis.setTimeout(run, waitMs);
  const stop = (): void => {
    globalThis.clearTimeout(timer);
    events.abort();
  };
  const back = (): void => {
    if (globalThis.document.visibilityState !== "hidden") run();
  };
  globalThis.addEventListener("online", back, { signal: events.signal });
  globalThis.document.addEventListener("visibilitychange", back, { signal: events.signal });
  return stop;
}
/** Set by the adapter when the page has no old server behind it. */
export function newServiceOnly(): boolean {
  return (globalThis as { matrixOnlyNew?: unknown }).matrixOnlyNew === true;
}
