// The page prints only a status after "Tools were not saved" and "Defaults were
// not saved". An error of the request itself is shown as it reads, so a refused
// edit names its reason. Nothing is saved later on its own.
const said: Record<string, string> = {
  "stale settings": "They were changed elsewhere. Open these settings again.",
  "invalid settings": "The service does not accept these values. Open these settings again.",
  "unsupported override": "The agent defaults do not allow this choice.",
  "unsupported task preset": "This model is not offered for calls.",
  "preset needs target": "Turn on this agent before choosing its model.",
  "memory unavailable": "Memory is not available for this session.",
  "session unavailable": "The session cannot be changed now.",
};

export class NotSaved extends Error {
  constructor(what: string, reason: string) {
    super(`${what} were not saved. ${reason}`);
  }
}

/** Only a missing fresh sign-in (428) leads to one. */
export async function refused(what: string, reply: Response, signal: AbortSignal): Promise<never> {
  if (reply.status === 428) {
    const text = "This choice needs a sign-in from the last five minutes. Sign in again, then choose it again.";
    // Not awaited: the page would keep the settings locked behind the question.
    void (globalThis.matrixAsk?.({ title: "Verify with Cardea", text,
      confirm: "Continue to Cardea", cancel: "Cancel", signal })
      .then((yes) => { if (yes) window.location.assign("/auth/sign-in"); }) ?? Promise.resolve()).catch(error => globalThis.reportError(error));
    throw new NotSaved(what, text);
  }
  const reason = await reply.text().catch(() => "");
  throw new NotSaved(what, (Object.hasOwn(said, reason) ? said[reason] : undefined) ?? "Open these settings again and check them.");
}
