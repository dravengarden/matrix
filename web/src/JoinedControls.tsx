import { currentOptionName } from "./desktop/runConfigOptions";
import type { ConfigOption } from "./protocol";
import { heldReason, serviceMark } from "./service/serviceFunctions";
import { Tune } from "@mui/icons-material";
import { Button, Dialog, DialogActions, DialogContent, DialogTitle, IconButton, MenuItem, TextField, Typography } from "@mui/material";
import { useState } from "react";
import { guidanceKey, type Guidance, offeredControls, readGuidance, sendGuidance, type Steer } from "./joinedOffers";
import { chooseOption } from "./service/sessionOffers";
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
  return <>
    <Button
      size="small"
      {...(receipt || available ? {} : serviceMark("composer.steer", id))}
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

/** Access, model, effort and guidance for a conversation of the new Matrix.
 * What the service does not offer right now keeps its place and says why. */
export function JoinedControls({ id }: { id: string }) {
  const { session, rawOptions, connected } = useSessionStartStore(id);
  const { mode, options, prompt } = offeredControls(id, session, rawOptions);
  const access = rawOptions.find((option) => option.id === "mode" && option.options.length > 0);
  const current = rawOptions
    .filter((option) => option.id === "mode" || option.id === "model" || option.id.includes("effort"))
    .map(currentOptionName)
    .join(" · ");
  const [open, setOpen] = useState(false);
  const [failed, setFailed] = useState(false);
  const label = "Access, model and effort";
  const choice = (option: ConfigOption, name: string, held?: string, note?: string) => (
    <TextField key={option.id} select fullWidth margin="normal" disabled={!connected || Boolean(held)}
      label={name} helperText={held ?? note}
      value={String(option.currentValue)}
      onChange={(event) => {
        const selected = option.options.find((row) => String(row.value) === event.target.value);
        if (selected) setFailed(!chooseOption(id, option.id, selected.value));
      }}>
      {option.options.map((row) => <MenuItem key={String(row.value)} value={String(row.value)}>{row.name}</MenuItem>)}
    </TextField>
  );
  const now = session?.next_mode_now;
  const before = now && (access?.options.find((row) => row.value === now)?.name ?? now);
  return <>
    {!mode && options.length === 0 && (
      <IconButton
        aria-label={current ? `${label} · ${current}` : label}
        {...serviceMark("composer.model", id)}
      >
        <Tune />
      </IconButton>
    )}
    {(mode || options.length > 0) && <>
      <IconButton aria-label={label} title={current} onClick={() => { setFailed(false); setOpen(true); }}>
        <Tune />
      </IconButton>
      <Dialog open={open} onClose={() => setOpen(false)} fullWidth maxWidth="xs">
        <DialogTitle>{label}</DialogTitle>
        <DialogContent>
          {access && choice(access, "Access", heldReason("composer.mode", id, session ?? undefined),
            before ? `From the next prompt. Until then ${before}.` : undefined)}
          {options.map((option) => choice(option, option.id === "model" ? "Model" : "Effort"))}
          {(failed || !connected) && <Typography role="status">Reconnect to change these settings.</Typography>}
        </DialogContent>
        <DialogActions><Button onClick={() => setOpen(false)}>Done</Button></DialogActions>
      </Dialog>
    </>}
    <GuidanceButton id={id} prompt={connected ? prompt : undefined} />
  </>;
}
