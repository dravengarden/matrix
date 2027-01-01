import { useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";

// Page side of the optional matrix-recovery event, like WaitingDecision.
interface Recovery {
  approval: { text: string; close(dismiss: boolean): void };
  missing: { key: string; valid(): boolean; end(): Promise<void> };
  paid: { text: string; files: number; choose(send: boolean): Promise<void> };
}

function listen(change: () => void) {
  window.addEventListener("matrix-recovery", change);
  return () => window.removeEventListener("matrix-recovery", change);
}

function current() {
  return (window as Window & { matrixRecovery?: Partial<Recovery> }).matrixRecovery;
}

function ApprovalCopy({ choice }: { choice: Recovery["approval"] }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    dialog.current?.showModal();
  }, [choice]);
  return (
    <dialog ref={dialog} style={{ maxWidth: "min(30rem, 80vw)" }} onClose={() => choice.close(false)}>
      <p>You were writing an approval reply before the page reloaded. Copy any text you still need. Check the request before answering.</p>
      <textarea aria-label="Recovered approval text" readOnly value={choice.text} rows={5} style={{ width: "100%" }} />
      <button onClick={() => choice.close(true)}>Dismiss recovered text</button>
    </dialog>
  );
}

function MissingWorker({ choice }: { choice: Recovery["missing"] }) {
  const [busy, setBusy] = useState(false);
  async function end() {
    if (busy || !choice.valid()) return;
    if (!window.confirm("Has the operator verified that this worker has stopped? End anyway frees its place. Last output may be missing. Unknown prompts stay unknown. Do not resend them.")) return;
    setBusy(true);
    try {
      await choice.end();
    } finally {
      setBusy(false);
    }
  }
  return (
    <button type="button" style={{ position: "fixed", bottom: "15%", right: "5%", zIndex: 1200, padding: 10 }}
      disabled={busy} onClick={end}>End anyway</button>
  );
}

function PaidReturn({ choice }: { choice: Recovery["paid"] }) {
  return (
    <aside role="status" style={{
      position: "fixed", bottom: "22%", left: "5%", maxWidth: "90%", zIndex: 1200,
      background: "Canvas", color: "CanvasText", padding: 10, border: "1px solid", borderRadius: 8,
    }}>
      Not sent{choice.files ? " · Attachments " + choice.files : ""}
      <div style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere", maxHeight: "20vh", overflow: "auto" }}>
        {choice.text}
      </div>
      <button onClick={() => choice.choose(true)}>Send again</button>
      <button onClick={() => choice.choose(false)}>Take back</button>
    </aside>
  );
}

// Read the cards synchronously before the adapter reloads the page.
function collectReplies(event: Event) {
  const replies = (event as CustomEvent<string[]>).detail;
  for (const field of document.querySelectorAll<HTMLTextAreaElement>("[data-approval-session] textarea")) {
    if (!field.disabled && field.getAttribute("aria-hidden") !== "true" && field.value.trim()) {
      replies.push(field.value);
    }
  }
}

export function RecoveryControls() {
  const choices = useSyncExternalStore(listen, current);
  useLayoutEffect(() => {
    window.addEventListener("matrix-keep-approval", collectReplies);
    return () => window.removeEventListener("matrix-keep-approval", collectReplies);
  }, []);
  if (!choices) return null;
  return createPortal(
    <>
      {choices.approval && <ApprovalCopy choice={choices.approval} />}
      {choices.missing && <MissingWorker key={choices.missing.key} choice={choices.missing} />}
      {choices.paid && <PaidReturn choice={choices.paid} />}
    </>,
    document.body,
  );
}
