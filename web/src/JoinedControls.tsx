import { Button, Dialog, DialogActions, DialogContent, DialogTitle, TextField, Typography } from "@mui/material";
import { useState } from "react";
import { guidanceKey, type Guidance, offeredControls, readGuidance, sendGuidance, type Steer } from "./joinedOffers";
import { useSessionStartStore } from "./useSessionStartController";

function receiptLabel(state: string) {
  switch (state) {
    case "waiting":
    case "sending": return "Accepted. Check the conversation for delivery.";
    case "taken": return "Guidance delivered.";
    case "not_delivered": return "Guidance was not delivered.";
    default: return "Delivery unclear. Check the conversation before acting.";
  }
}

function GuidanceButton({ id, prompt }: { id: string; prompt: string | undefined }) {
  const steer = typeof window === "undefined" ? undefined : (window as Window & { matrixSteer?: Steer }).matrixSteer;
  const [receipt, setReceipt] = useState<Guidance | null>(() => {
    try { return readGuidance(sessionStorage, id); } catch { return null; }
  });
  const [target, setTarget] = useState<string>();
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const available = prompt && typeof steer === "function";
  const stale = !available || prompt !== target;
  const slash = text.trimStart().startsWith("/");
  async function submit() {
    if (!target || !steer || stale || busy || receipt) return;
    setBusy(true);
    try {
      const result = await sendGuidance(sessionStorage, {
        session: id, prompt: target, text, operation: crypto.randomUUID(),
      }, prompt, steer);
      if (result) {
        setReceipt(result);
        setText("");
      } else {
        setError("Not sent. Check the current turn and saved guidance.");
      }
    } catch {
      setError("Not sent. This tab could not save the text.");
    } finally {
      setBusy(false);
    }
  }
  function close() {
    setTarget(undefined);
    setError("");
  }
  // Outside such a turn the delivery menu is the only place that names Steer.
  if (!receipt && !available && target === undefined) return null;
  return <>
    <Button
      size="small"
      onClick={() => setTarget(receipt?.prompt ?? prompt)}
    >
      {receipt ? "Review guidance" : "Steer"}
    </Button>
    <Dialog open={target !== undefined} onClose={close} fullWidth maxWidth="xs">
      <DialogTitle>{receipt ? "Saved guidance" : "Steer this turn"}</DialogTitle>
      <DialogContent>
        {receipt ? <>
          <Typography role="status">{receiptLabel(receipt.state)} {receipt.reason}</Typography>
          <Typography sx={{ mt: 1, whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{receipt.text}</Typography>
        </> : (
          <TextField label="Guidance" fullWidth multiline minRows={3} margin="dense" value={text}
            disabled={busy} onChange={(event) => setText(event.target.value)}
            helperText={stale ? "This turn is no longer available." : slash ? "Enter text without a leading slash." : "For the current turn only."} />
        )}
        {error && <Typography role="alert">{error}</Typography>}
      </DialogContent>
      <DialogActions>
        <Button onClick={close}>Close</Button>
        {receipt ? (
          <Button onClick={() => {
            try {
              sessionStorage.removeItem(guidanceKey(id));
              setReceipt(null);
              close();
            } catch { setError("Could not remove the saved copy."); }
          }}>Remove local copy</Button>
        ) : (
          <Button disabled={busy || stale || !text.trim() || slash} onClick={() => void submit()}>Send guidance</Button>
        )}
      </DialogActions>
    </Dialog>
  </>;
}

/** Guidance for a running turn that accepts it. Access, model and effort are
 * in the session settings, as for every session. */
export function JoinedControls({ id }: { id: string }) {
  const { session, connected } = useSessionStartStore(id);
  const { prompt } = offeredControls(id, session);
  return <GuidanceButton id={id} prompt={connected ? prompt : undefined} />;
}
