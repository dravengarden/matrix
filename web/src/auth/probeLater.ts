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

/** Why the last sign-in at the new Matrix did not work. Its callback returns to
 * the app with one of these words (`next/crates/signin/src/oidc.rs`). */
const WORDS: Readonly<Record<string, string>> = {
  cancelled: "Sign-in was cancelled. Nothing changed.",
  expired: "This sign-in took too long or was already used. Sign in again.",
  busy: "Too many sign-ins were started. Wait five minutes, then try again.",
  unavailable: "The sign-in service did not answer. Try again in a moment.",
  failed: "Sign-in did not work. Try again.",
};
const NAME = "sign-in";

/** The message for an address, and the address without it. */
export function signInAnswer(href: string): { message: string | null; href: string } {
  const url = new URL(href);
  const word = url.searchParams.get(NAME);
  if (word === null) return { message: null, href };
  url.searchParams.delete(NAME);
  return {
    message: Object.hasOwn(WORDS, word) ? (WORDS[word] ?? null) : (WORDS["failed"] ?? null),
    href: url.href,
  };
}

let message: string | null = null;
if (globalThis.location !== undefined) {
  try {
    const answer = signInAnswer(globalThis.location.href);
    message = answer.message;
    if (answer.href !== globalThis.location.href)
      globalThis.history.replaceState(globalThis.history.state, "", answer.href);
  } catch {
    // Without an address there is no answer.
  }
}
/** Read once per load, so a later reload does not repeat it. */
export function lastSignInAnswer(): string | null {
  const answer = message;
  message = null;
  return answer;
}
