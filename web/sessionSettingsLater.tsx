// The settings of a session, for a running one and for one that has not begun.
// They are read after the first conversation. Opened earlier they say so.
import type { ComponentProps, JSX } from "react";
import { useEffect } from "react";
import { Typography } from "@mui/material";
import { laterPart } from "./later";
import { storedParts } from "./lazyParts";
import { Sheet } from "./src/Sheet";

type Shown = typeof import("./src/ComposerSheet").ComposerSheet;
type Start = typeof import("./src/SessionStartSettings").SessionStartSettings;
const sheet = laterPart(() => import("./src/ComposerSheet"));
const start = laterPart(() => import("./src/SessionStartSettings"));
// The stored app opens an empty session with them in place.
void storedParts().then((stored) => { if (stored.size > 0) start.want(); });

export function ComposerSheet(props: ComponentProps<Shown>): JSX.Element | null {
  const here = sheet.use();
  const { open, onClose } = props;
  useEffect(() => { if (open) sheet.want(); }, [open]);
  if (here) return <here.ComposerSheet {...props} />;
  if (!open) return null;
  return (
    <Sheet open onClose={onClose} title="Session settings">
      <Typography role="status" variant="body2" sx={{ p: 2, color: "text.secondary" }}>Loading session settings…</Typography>
    </Sheet>
  );
}

export function SessionStartSettings(props: ComponentProps<Start>): JSX.Element {
  const here = start.use();
  useEffect(() => { start.want(); }, []);
  if (here) return <here.SessionStartSettings {...props} />;
  return <Typography role="status" variant="body2" sx={{ p: 2, color: "text.secondary" }}>Loading the settings…</Typography>;
}
