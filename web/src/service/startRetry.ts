import { useState } from "react";
import { joinedSession } from "../joinedSession";
import { reloadSession } from "../sessionReload";
import { manageSession } from "./manageSession";
import { useSessionMeta } from "./sessionOffers";

/** Starts a session again that did not start. The new Matrix resumes it, so
 * that its kept prompt runs once. `held` says what to do where it cannot. */
export function useStartRetry(sessionId: string) {
  const joined = joinedSession(sessionId);
  const offered = useSessionMeta(sessionId)?.next_resume === true;
  const [retrying, setRetrying] = useState(false);
  const [error, setError] = useState("");
  const retry = (): void => {
    setRetrying(true);
    setError("");
    void (joined ? manageSession(sessionId, { kind: "resume" }) : reloadSession(sessionId))
      .catch((failure: unknown) =>
        setError(failure instanceof Error ? failure.message : "Retry did not start"),
      )
      .finally(() => setRetrying(false));
  };
  const held = joined && !offered
    ? "This session cannot be started again now. Copy the prompt into a new session if it stays like this."
    : undefined;
  return { held, retrying, error, retry };
}
