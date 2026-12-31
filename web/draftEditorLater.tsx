// The editor of drafts, read after the first conversation or with the first
// draft that is opened.
import type { ComponentProps, JSX } from "react";
import { useEffect } from "react";
import { Typography } from "@mui/material";
import { laterPart } from "./later";

export type { DraftFlush, DraftMobileChrome } from "./src/documents/DraftEditor";
type Editor = typeof import("./src/documents/DraftEditor").DraftEditor;
const part = laterPart(() => import("./src/documents/DraftEditor"));

export function DraftEditor(props: ComponentProps<Editor>): JSX.Element {
  const here = part.use();
  useEffect(() => { part.want(); }, []);
  if (here) return <here.DraftEditor {...props} />;
  return <Typography role="status" variant="body2" sx={{ p: 2, color: "text.secondary" }}>Loading the draft…</Typography>;
}
