import { useEffect, useRef } from "react";
import { isEditableTarget } from "./desktop/commands/desktopKeyOwnership";
import { notify, useMobileReviewState, useStoreSelector } from "./store";

/** The focused field holds words of the person. */
function typing(): boolean {
  const field = document.activeElement;
  if (!isEditableTarget(field)) return false;
  if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement)
    return field.value !== "";
  const words = field?.cloneNode(true) as Element;
  for (const hint of words.querySelectorAll(".cm-placeholder")) hint.remove();
  return (words.textContent ?? "").trim() !== "";
}

// Several surfaces follow one request. Together they make one notice.
let offered: { readonly key: string; readonly open: (() => void)[] } | undefined;

function offer(sessionId: string, revision: number, path: string, open: () => void): void {
  const key = `${sessionId} ${revision}`;
  if (offered?.key === key) {
    offered.open.push(open);
    return;
  }
  const all = [open];
  offered = { key, open: all };
  notify(`The agent wants to show ${path}`, "info", sessionId, {
    label: "Open",
    run: () => {
      for (const one of all) one();
    },
  });
}

/** Live navigation only: hydration and switching sessions never steal focus,
 * and an agent takes nobody away who is typing. */
export function useReviewOpenRequest(
  sessionId: string | undefined,
  open: () => void,
): void {
  const review = useMobileReviewState(sessionId);
  const ready = useStoreSelector((state) =>
    !!sessionId && state.mobileReviewReady.has(sessionId)
  );
  const seen = useRef<
    { sessionId: string | undefined; revision: number } | undefined
  >(undefined);
  const action = useRef(open);
  action.current = open;
  const reveal = useRef(review.reveal);
  reveal.current = review.reveal;
  useEffect(() => {
    if (!ready) {
      seen.current = undefined;
      return;
    }
    const revision = review.reveal_revision ?? 0;
    const previous = seen.current;
    seen.current = { sessionId, revision };
    if (!sessionId || previous?.sessionId !== sessionId || revision <= previous.revision) return;
    const asked = reveal.current;
    if (asked?.agent && asked.revision === revision && typing())
      offer(sessionId, revision, asked.path, () => action.current());
    else action.current();
  }, [sessionId, ready, review.reveal_revision]);
}
