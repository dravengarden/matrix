import { cssTint, tokenVar } from "../../ui/themes/variables";
import { Refresh } from "@mui/icons-material";
import { Box, Button, Stack, Typography } from "@mui/material";

import type { ReviewTarget } from "./DocumentView";

export function DocumentLoadErrorView({
  error,
  targetKind,
  onRetry,
}: {
  error: number | "network";
  targetKind: Exclude<ReviewTarget, { kind: "changes" }>["kind"];
  onRetry: () => void;
}): React.JSX.Element {
    const missing = error === 404;
    const unsupported = error === 415;
    const invalid = error === 400;
    const closed = error === 403;
    const retryable = !missing && !unsupported && !invalid && !closed;
    return (
      <Box
        role="alert"
        sx={{
          flex: 1,
          minHeight: 0,
          display: "grid",
          placeItems: "center",
          px: 3,
          py: 6,
        }}
      >
        <Stack
          alignItems="center"
          spacing={1.25}
          sx={{ width: "min(100%, 420px)", textAlign: "center" }}
        >
          <Box
            sx={{
              width: 48,
              height: 48,
              display: "grid",
              placeItems: "center",
              borderRadius: "50%",
              color: "error.main",
              bgcolor: cssTint(tokenVar("status.error.solid"), 0.1),
            }}
          >
            <Refresh />
          </Box>
          <Typography variant="subtitle1" fontWeight={750}>
            {missing
              ? "This file is no longer available"
              : unsupported
              ? "This is a binary file"
              : invalid || closed
              ? "This file can’t be opened"
              : targetKind === "diff"
              ? "Couldn’t load this diff"
              : "Couldn’t load this file"}
          </Typography>
          <Typography variant="body2" color="text.secondary">
            {missing
              ? "It may have been moved or deleted in the worktree."
              : unsupported
              ? "Matrix can preview text, images, SVG, and Mermaid files, but not compiled programs or other binary data."
              : invalid
              ? "The saved path or file snapshot is no longer valid."
              : closed
              ? "Files that may hold secrets stay closed here."
              : "The connection may have been interrupted. Your tabs and reading position are preserved."}
          </Typography>
          {retryable && (
            <Button
              variant="contained"
              startIcon={<Refresh />}
              onClick={onRetry}
              sx={{ mt: 0.75, textTransform: "none", borderRadius: 2 }}
            >
              Try again
            </Button>
          )}
        </Stack>
      </Box>
    );
}

export function DocumentPendingUpdateBanner({
  kind,
  onAction,
}: {
  kind: "content" | "removed";
  onAction: () => void;
}): React.JSX.Element {
  return (
    <Box
      role="status"
      sx={{
        position: "absolute",
        left: 0,
        right: 0,
        bottom: 16,
        zIndex: 2,
        mx: "auto",
        width: "fit-content",
        maxWidth: "calc(100% - 32px)",
        display: "flex",
        alignItems: "center",
        gap: 1,
        pl: 1.75,
        pr: 0.5,
        py: 0.5,
        borderRadius: 999,
        border: 1,
        borderColor: "divider",
        bgcolor: "background.paper",
      }}
    >
      <Typography variant="body2" color="text.secondary" noWrap>
        {kind === "removed" ? "This file was removed" : "This file changed"}
      </Typography>
      <Button
        size="small"
        startIcon={kind === "content" ? <Refresh fontSize="small" /> : undefined}
        onClick={onAction}
        sx={{ textTransform: "none", borderRadius: 999 }}
      >
        {kind === "removed" ? "Close" : "Refresh"}
      </Button>
    </Box>
  );
}
