import { type ComponentProps, useEffect, useState } from "react";
import { TurnStatusOverlay as Status } from "./src/TurnStatusOverlay";
import { WidgetChip } from "./src/ui";
import { loadOlder } from "./src/store/history";
import { useStoreSelector } from "./src/store/state";

// The normal history cursor coalesces scrolling and the lookup. Prepending
// preserves the reader's anchor. The ordinary approval UI replaces this slot
// as soon as it has the request, without moving focus or scrolling to it.
export function FindQuestion({ session }: { session: string }) {
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const ready = useStoreSelector(s => s.hydrated.has(session) && s.transcriptSources.get(session)?.source === "live");
  useEffect(() => {
    if (!ready) return;
    let stopped = false;
    const seek = async () => {
      const allowed: unknown = Reflect.get(globalThis, "matrixCanSeek");
      while (!stopped && (attempt || (typeof allowed === "function" && allowed(session)))) {
        if (!await loadOlder(session)) break;
        // Let the question card mount before deciding whether to go on.
        await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
      }
      if (!stopped) setBusy(false);
    };
    const frame = requestAnimationFrame(() => void seek());
    return () => { stopped = true; cancelAnimationFrame(frame); };
  }, [session, ready, attempt]);
  return <WidgetChip busy={busy} busyLabel="Finding the question" onClick={() => {
    setBusy(true);
    setAttempt(n => n + 1);
  }}>Go to the question</WidgetChip>;
}

export function TurnStatusOverlay(props: ComponentProps<typeof Status>) {
  const attention = useStoreSelector(s => s.sessionsById.get(props.sessionId)?.attention);
  return <>
    {attention && (attention.approvals || attention.questions)
      ? <FindQuestion key={props.sessionId} session={props.sessionId} /> : null}
    <Status {...props} />
  </>;
}
