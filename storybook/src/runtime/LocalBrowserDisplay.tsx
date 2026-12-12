import React, { useEffect, useState } from "react";
import { Box, Button, Typography } from "@mui/material";
import type { MachineBrowserViewerProps } from "@cowboy/web/machineBrowser/MachineBrowserViewer";

// Only the remote framebuffer is simulated. Commands stay inside this story.
export default function LocalDisplay({
  account,
  target,
  onControls,
  onKeyboard,
  onRemoteClipboard,
}: MachineBrowserViewerProps) {
  const [action, setAction] = useState("Example page");
  useEffect(() => {
    let keyboard = false;
    onControls({
      account,
      target,
      attachmentId: "demo",
      chord: setAction,
      paste: (text) => setAction(`Pasted: ${text}`),
      openAddress: setAction,
      toggleKeyboard: () => onKeyboard((keyboard = !keyboard)),
    });
    return () => onControls(undefined);
  }, [account, target, onControls, onKeyboard]);
  return (
    <Box sx={{ flex: 1, p: 3, bgcolor: "background.default", overflowWrap: "anywhere" }}>
      <Typography variant="h6">{action}</Typography>
      <Button onClick={() => onRemoteClipboard("https://example.com/")}>
        Copy link in remote browser
      </Button>
    </Box>
  );
}
