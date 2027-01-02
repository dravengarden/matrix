import { FreshSignIn } from "./FreshSignIn";
import { RecoveryControls } from "./RecoveryControls";
import { Button, Snackbar, Typography } from "@mui/material";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useActiveSessionId } from "./src/controlPlane";
import { useSessionById } from "./src/useSessionMetaStore";
import { useNextAgentQueueState } from "./src/useDeliveryAndQueueStore";
import { SessionReloadDialog } from "./src/SessionReloadDialog";
import { ConfirmSheet } from "./src/Sheet";
import { discardQueued } from "./src/store/queueRecovery";
import { qClients, qStatus, subscribe } from "./src/store/state";

interface Decision {
  id: string;
  session: string;
  operation: string;
  text: string;
  files: number;
  reason?: string;
  restored: boolean;
  decide(send: boolean): Promise<void>;
}

function listen(change: () => void) {
  window.addEventListener("matrix-waiting-decision", change);
  return () => window.removeEventListener("matrix-waiting-decision", change);
}

function current() {
  return (window as Window & { matrixWaitingDecision?: Decision }).matrixWaitingDecision;
}

interface SlowMessage {
  session: string;
  operation: string;
  reason: string;
  text: string;
  files: number;
  stopping: boolean;
  stop(): Promise<void>;
}
function slowMessages() {
  return (window as Window & { matrixSlowMessages?: SlowMessage[] }).matrixSlowMessages;
}

// Keep the session list and task Stop reachable. Return the same notice
// when the person closes the drawer or task inspector.
const noticeStyle = {
  "body:has([data-mobile-drawer-presented='true'], [data-background-tasks-inspector]) &": {
    display: "none",
  },
  zIndex: (theme: import("@mui/material").Theme) => theme.zIndex.modal - 1,
};

interface LaunchChoice {
  session: string;
  title: string;
  text: string;
  confirm: string;
  cancel: string;
  signal: AbortSignal;
}

// Keep the underlying Reload dialog mounted. Closing either dialog
// must never consent to ending a worker or starting a replacement.
function LaunchDecision() {
  const [current, show] = useState<{ choice: LaunchChoice; decide: (yes: boolean) => void }>();
  const session = useActiveSessionId();
  useEffect(() => {
    const host = window as Window & {
      matrixLaunchAsk?: (choice: LaunchChoice) => Promise<boolean>;
    };
    let pending: (() => void) | undefined;
    host.matrixLaunchAsk = (choice) => new Promise<boolean>((resolve) => {
      if (session !== choice.session || pending || choice.signal.aborted) return resolve(false);
      const finish = (yes: boolean) => {
        if (pending !== cancel) return;
        pending = undefined;
        choice.signal.removeEventListener("abort", cancel);
        show(undefined);
        resolve(yes);
      };
      const cancel = () => finish(false);
      pending = cancel;
      choice.signal.addEventListener("abort", cancel);
      show({ choice, decide: finish });
    });
    return () => {
      delete host.matrixLaunchAsk;
      pending?.();
    };
  }, [session]);
  if (!current) return null;
  const { choice, decide } = current;
  return (
    <ConfirmSheet
      open
      title={choice.title}
      onClose={() => decide(false)}
      actions={
        <>
          <Button onClick={() => decide(false)}>{choice.cancel}</Button>
          <Button color="warning" onClick={() => decide(true)}>{choice.confirm}</Button>
        </>
      }
    >
      <Typography>{choice.text}</Typography>
    </ConfirmSheet>
  );
}

export function WaitingDecision() {
  return <><RecoveryControls /><FreshSignIn /><LaunchDecision /><MessageDecision /></>;
}

// The offline queue belongs to the original page until its socket comes
// back. Show the same decision while the durable row waits here.
function useOfflinePrompt(session: string | null) {
  const [waiting, set] = useState<SlowMessage>();
  useEffect(() => {
    set(undefined);
    const stop = (window as Window & {
      matrixOfflineStop?: (session: string, id: string, mark: string) => Promise<void>;
    }).matrixOfflineStop;
    if (!session || !stop) return;
    let shown: string | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const read = () => {
      const item = qClients.get(session)?.pending().find(m =>
        ["addQueue","frontQueue","submitPrompt"].includes(m.name) && qStatus.get(m.id) === "pending");
      const args = item?.args as {press?: {ledger?: string}; row?: {
        origin?: string; currentTurn?: unknown; cmid?: string; text: string; attachments: unknown[];
      }} | undefined;
      const row = args?.row;
      const mark = args?.press?.ledger;
      const id = row?.origin === "composer" && !row.currentTurn && row.cmid === item?.id && mark ? item?.id : undefined;
      if (shown === id) return;
      clearTimeout(timer);
      shown = id;
      set(undefined);
      if (!row || !id || !mark) return;
      timer = setTimeout(() => set({
        session, operation:id, text:row.text, files:row.attachments.length,
        reason:"Waiting for connection.", stopping:false,
        async stop() {
          if (shown !== id) return;
          await stop(session,id,mark);
          set(m => m?.operation === id ? {...m,stopping:true} : m);
        },
      }), 10000);
    };
    read();
    const off = subscribe(read);
    return () => { off(); clearTimeout(timer); };
  }, [session]);
  return waiting?.session === session ? waiting : undefined;
}

function MessageDecision() {
  const item = useSyncExternalStore(listen, current);
  const slow = useSyncExternalStore(listen, slowMessages);
  const session = useActiveSessionId();
  const offline = useOfflinePrompt(session);
  if (item) return <WaitingMessage key={item.operation} item={item} />;
  const waiting = slow?.find((m) => m.session === session) ?? offline ?? slow?.[0];
  if (waiting) return <SlowDelivery key={waiting.operation} item={waiting} />;
  return session ? <WorkerWait key={session} id={session} /> : null;
}

// Without an outgoing queue head the transcript has no line on which
// to offer Reload. Use the same confirmation as the conversation.
function WorkerWait({ id }: { id: string }) {
  const session = useSessionById(id);
  const { queue } = useNextAgentQueueState(id);
  const [open, show] = useState(false);
  const check = session && "next_delivery_check" in session && session.next_delivery_check === true;
  if (
    !session ||
    (!check && session.resource_wait_action !== "reload") ||
    !session.resource_wait ||
    session.system ||
    session.closing ||
    // The bar below the conversation has the same words and button.
    (session.next_start !== undefined && session.status === "crashed") ||
    session.trashed_at_ms !== undefined
  )
    return null;
  if (open && !check) return <SessionReloadDialog session={session} onClose={() => show(false)} />;
  if (queue?.[0]?.serverOrigin?.kind === "owner" && !session.paused && session.status !== "busy")
    return null;
  return (
    <Snackbar
      open
      anchorOrigin={{ vertical: "top", horizontal: "center" }}
      sx={noticeStyle}
      message={session.resource_wait}
      action={
        check ? undefined : (
          <Button color="inherit" onClick={() => show(true)}>
            Reload session runtime
          </Button>
        )
      }
    />
  );
}

function SlowDelivery({ item }: { item: SlowMessage }) {
  const [open, show] = useState(false);
  const [status, setStatus] = useState("");
  const title = useSessionById(item.session)?.title || item.session;
  async function copy() {
    try {
      await navigator.clipboard.writeText(item.text);
      setStatus("Copied.");
    } catch {
      setStatus("Select the text above to copy it.");
    }
  }
  const message = item.stopping
    ? "Taking back the message. Waiting for confirmation."
    : "Delivery not confirmed. " + item.reason + " Still trying.";
  if (!open)
    return (
      <Snackbar
        open
        anchorOrigin={{ vertical: "top", horizontal: "center" }}
        sx={noticeStyle}
        message={title + " · " + message}
        action={
          <Button color="inherit" onClick={() => show(true)}>
            Check message
          </Button>
        }
      />
    );
  return (
    <ConfirmSheet
      open
      onClose={() => show(false)}
      title={title}
      actions={
        <>
          {item.text && <Button onClick={() => void copy()}>Copy text</Button>}
          <Button onClick={() => show(false)}>{item.stopping ? "Close" : "Keep trying"}</Button>
          <Button
            disabled={item.stopping}
            onClick={() =>
              void item.stop().catch(() => setStatus("Check device storage before leaving."))
            }
          >
            Take back
          </Button>
        </>
      }
    >
      <Typography>{message}</Typography>
      <Typography
        sx={{
          whiteSpace: "pre-wrap",
          overflowWrap: "anywhere",
          userSelect: "text",
          maxHeight: "30dvh",
          overflow: "auto",
        }}
      >
        {item.text}
      </Typography>
      {item.files > 0 && <Typography>Attachments: {item.files}</Typography>}
      <Typography>
        This message is saved in this browser. Later messages in this conversation wait behind it.
        Copy the text to keep it. Take back stops retries and checks whether the service already
        accepted it.
      </Typography>
      {status && <Typography role="status">{status}</Typography>}
    </ConfirmSheet>
  );
}

function WaitingMessage({ item }: { item: Decision }) {
  const [open, show] = useState(true);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const { session, operation } = item;
  const title = useSessionById(session)?.title || session;
  // The delivery journal keeps the exact request. Retire only its optimistic
  // copy, including when the queue hydrates after the restore announcement.
  useEffect(() => {
    let removing = false;
    const retire = () => {
      if (
        removing ||
        !qClients
          .get(session)
          ?.pending()
          .some((m) => m.id === operation)
      )
        return;
      removing = true;
      void discardQueued(session, operation)
        .catch(() => setError("Check device storage."))
        .finally(() => {
          removing = false;
        });
    };
    retire();
    return subscribe(retire);
  }, [session, operation]);
  async function choose(send: boolean) {
    if (pending || current() !== item) return;
    setPending(true);
    try {
      await discardQueued(session, operation);
      await item.decide(send);
    } catch {
      setError("Could not save your choice. Check the connection and device storage.");
    } finally {
      setPending(false);
    }
  }
  if (!open)
    return (
      <Snackbar
        open
        message={item.restored ? "Message from before a restore" : "Message waiting for your decision"}
        action={
          <Button color="inherit" onClick={() => show(true)}>
            Check message
          </Button>
        }
      />
    );
  return (
    <ConfirmSheet
      open
      onClose={() => show(false)}
      title={item.restored ? "The service was restored" : "Send this message?"}
      actions={
        <>
          <Button disabled={pending} onClick={() => void choose(false)}>
            Discard
          </Button>
          <Button disabled={pending} onClick={() => void choose(true)}>
            Send again as new
          </Button>
        </>
      }
    >
      <Typography>
        {item.restored || item.reason ? "" : "It cannot be confirmed which conversation this was written in. "}
        Check {title} first. This message may already have run. Discard removes only the waiting
        copy on this device.
      </Typography>
      <Typography sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{item.text}</Typography>
      {item.files > 0 && <Typography>Attachments: {item.files}</Typography>}
      {item.reason && <Typography>{item.reason}</Typography>}
      {error && <Typography role="alert">{error}</Typography>}
    </ConfirmSheet>
  );
}
