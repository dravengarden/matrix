import { useState } from "react";
import { joinedSession } from "../joinedSession";
import { reloadSession } from "../sessionReload";
import { manageSession } from "./manageSession";
import { barsRelease, heldBack, heldSessionText } from "./accountHold";
import { useSessionMeta } from "./sessionOffers";

export interface ResumeOffer {
  readonly text: string;
  readonly error: string;
  /** Missing while the person cannot press it. */
  readonly resume?: () => void;
  readonly busy: boolean;
}

/** One press ends a dead worker, and the session goes on with what waits. */
export function useResumeOffer(sessionId: string): ResumeOffer | undefined {
  const row = useSessionMeta(sessionId);
  const again = row?.next_again;
  const { retrying, error, retry } = useStartRetry(sessionId);
  if (!heldBack(row) || !joinedSession(sessionId)) return undefined;
  if (again === "held" || barsRelease(row?.next_holds ?? []))
    return { text: heldSessionText(row?.next_holds ?? [], row?.provider ?? ""), error, busy: false };
  const busy = retrying || again === "going";
  return { text: busy ? "Starting the agent again…" : RESUME_NEEDED, error, busy, resume: retry };
}
export const RESUME_NEEDED = "The agent has stopped. Nothing is sent until you press Resume.";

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
