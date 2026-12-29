import { Button, Snackbar, Typography } from "@mui/material";
import { useEffect, useState, useSyncExternalStore } from "react";
import { ConfirmSheet } from "./src/Sheet";
import { discardQueued } from "./src/store/queueRecovery";
import { qClients, subscribe } from "./src/store/state";

interface Decision {
  id: string;
  session: string;
  operation: string;
  text: string;
  files: number;
  reason?: string;
  decide(send: boolean): Promise<void>;
}

function listen(change: () => void) {
  window.addEventListener("matrix-waiting-decision", change);
  return () => window.removeEventListener("matrix-waiting-decision", change);
}

function current() {
  return (window as Window & { matrixWaitingDecision?: Decision }).matrixWaitingDecision;
}

export function WaitingDecision() {
  const item = useSyncExternalStore(listen, current);
  return item ? <WaitingMessage key={item.operation} item={item} /> : null;
}

function WaitingMessage({ item }: { item: Decision }) {
  const [open, show] = useState(true);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const { session, operation } = item;
  // The delivery journal keeps the exact request. Retire only its optimistic
  // copy, including when the queue hydrates after the restore announcement.
  useEffect(() => {
    let removing = false;
    const retire = () => {
      if (removing || !qClients.get(session)?.pending().some((m) => m.id === operation)) return;
      removing = true;
      void discardQueued(session, operation).catch(() => setError("Check device storage.")).finally(() => { removing = false; });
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
  if (!open) return <Snackbar open message="Message from before a restore"
    action={<Button color="inherit" onClick={() => show(true)}>Check message</Button>} />;
  return <ConfirmSheet open onClose={() => show(false)} title="The service was restored"
    actions={<>
      <Button disabled={pending} onClick={() => void choose(false)}>Discard</Button>
      <Button disabled={pending} onClick={() => void choose(true)}>Send again as new</Button>
    </>}>
    <Typography>Check {session} first. This message may already have run. Discard removes only the waiting copy on this device.</Typography>
    <Typography sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{item.text}</Typography>
    {item.files > 0 && <Typography>Attachments: {item.files}</Typography>}
    {item.reason && <Typography>{item.reason}</Typography>}
    {error && <Typography role="alert">{error}</Typography>}
  </ConfirmSheet>;
}
