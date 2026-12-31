// Settings, read after the first conversation. Opened earlier they say so.
import type { ComponentProps, JSX } from "react";
import { useEffect } from "react";
import { Typography } from "@mui/material";
import { laterPart } from "./later";
import { Sheet } from "./src/Sheet";

type Shell = typeof import("./src/SettingsShell").SettingsShell;
const part = laterPart(() => import("./src/SettingsShell"));

export function SettingsShell(props: ComponentProps<Shell>): JSX.Element | null {
  const here = part.use();
  const { open, onClose } = props;
  useEffect(() => { if (open) part.want(); }, [open]);
  if (here) return <here.SettingsShell {...props} />;
  if (!open) return null;
  return (
    <Sheet open onClose={onClose} title="Settings" cover portal>
      <Typography role="status" variant="body2" sx={{ p: 2, color: "text.secondary" }}>Loading Settings…</Typography>
    </Sheet>
  );
}
