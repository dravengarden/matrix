// The tools of the editor, read after the first conversation or when opened.
import type { JSX } from "react";
import { useEffect, useSyncExternalStore } from "react";
import { Typography } from "@mui/material";
import { laterPart } from "./later";
import { closeEditorExtensions, editorExtensionDialog } from "./src/editorExtensions/host";
import { Sheet } from "./src/Sheet";

const part = laterPart(() => import("./src/editorExtensions/EditorExtensionsDialog"));

export function EditorExtensionsDialog(): JSX.Element | null {
  const here = part.use();
  const open = useSyncExternalStore(editorExtensionDialog.subscribe, editorExtensionDialog.get, editorExtensionDialog.get) !== null;
  useEffect(() => { if (open) part.want(); }, [open]);
  if (here) return <here.EditorExtensionsDialog />;
  if (!open) return null;
  return (
    <Sheet open title="Editor extensions" onClose={closeEditorExtensions}>
      <Typography role="status" variant="body2" sx={{ p: 2, color: "text.secondary" }}>Loading the editor extensions…</Typography>
    </Sheet>
  );
}
