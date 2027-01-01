import { useContext, useEffect, useState } from "react";
import type { Status } from "./protocol";
import { ComposerRecovery, PutBackButton } from "./PutBackButton";
import { SessionReloadDialog } from "./SessionReloadDialog";
import {
  submitPrompt,
  useHasQueuedPrompts,
  useRecoverableLiveWorker,
  useSessionById,
} from "./useSessionMetaStore";
import { useHasOutgoingHead } from "./useOutgoingQueue";
import { TURN_CONTINUATION_PROMPT } from "./turnRecovery";

export function SessionStatusBar({
  sessionId,
  status,
  desktop = false,
  crashDetail,
  crashKey,
}: {
  sessionId: string;
  status: Status;
  desktop?: boolean;
  crashDetail: string | null;
  /** The live crash's row: Back to Prompt restores what was sent before it. */
  crashKey: string | null;
}): React.JSX.Element | null {
  const recoveryEnabled = useContext(ComposerRecovery);
  const recoverableLiveWorker = useRecoverableLiveWorker(sessionId);
  const session = useSessionById(sessionId);
  const queued = useHasQueuedPrompts(sessionId);
  const outgoing = useHasOutgoingHead(sessionId);
  const [continuing, setContinuing] = useState(false);
  const [reloadOpen, setReloadOpen] = useState(false);
  useEffect(() => {
    setReloadOpen(false);
  }, [sessionId]);
  const canReload =
    recoveryEnabled &&
    session !== undefined &&
    !session.system &&
    !session.closing &&
    session.trashed_at_ms === undefined;

  // The waiting message already carries the reason and the button.
  if (session?.next_start !== undefined && outgoing) return null;

  return (
    <>
      <SessionStatusBarView
        start={session?.next_start}
        status={status}
        desktop={desktop}
        queued={queued}
        crashDetail={crashDetail}
        crashKey={crashKey}
        recoverableLiveWorker={recoverableLiveWorker}
        recoveryEnabled={recoveryEnabled}
        continuing={continuing}
        onContinue={(): void => {
          setContinuing(true);
          void submitPrompt(sessionId, TURN_CONTINUATION_PROMPT).finally(() => setContinuing(false));
        }}
        onReload={canReload ? (): void => setReloadOpen(true) : undefined}
        putBackAction={
          crashKey !== null ? (
            <PutBackButton sessionId={sessionId} failureKey={crashKey} primary />
          ) : null
        }
      />
      {reloadOpen && canReload && (
        <SessionReloadDialog session={session} onClose={(): void => setReloadOpen(false)} />
      )}
    </>
  );
}

import { SessionStatusBarView } from "./SessionStatusBarView";
export { SessionStatusBarView, type SessionStatusBarViewProps } from "./SessionStatusBarView";
