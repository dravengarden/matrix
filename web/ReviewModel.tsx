import { Typography } from "@mui/material";
import { useSessionById } from "./src/useSessionMetaStore";

// The service resolves the choice again at admission. Never predict from
// the active tab or its own worker model, which may both be different.
export function ReviewModel({ session }: { session: string | undefined }) {
  const row = useSessionById(session ?? "");
  if (!row || !("next_reviewer" in row) || typeof row.next_reviewer !== "string") return null;
  return (
    <Typography component="span" variant="caption" color="text.secondary" sx={{ flexShrink: 0, px: 1 }}>
      Reviewer now · <span>{row.next_reviewer}</span>
    </Typography>
  );
}
