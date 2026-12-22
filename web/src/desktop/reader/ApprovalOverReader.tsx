import { Box } from "@mui/material";
import { type ReactNode, useRef } from "react";
import { uiSize } from "../../ui/tokens/designTokens";
import { tokenVar } from "../../ui/themes/variables";
import { APPROVAL_COVER, STATUS_COVER, useReaderCover } from "./useReaderCover";

/** Set by the reader's control row (`useDockClearance`) on this host. */
export const APPROVAL_HOST_ATTRIBUTE = "data-desktop-approval-host";
export const APPROVAL_BOTTOM = "--matrix-approval-bottom";

const approvalHost = (layer: HTMLElement) =>
  layer.closest<HTMLElement>(`[${APPROVAL_HOST_ATTRIBUTE}]`);
const reader = (layer: HTMLElement) =>
  layer.closest<HTMLElement>("[data-ui-conversation-reader]");

/**
 * A pane's reader with its approval request floating above the reader's control
 * row. In the flow below the reader, an arriving request pushed that row up and
 * put its own buttons where the row's controls had been under the pointer.
 */
export function ApprovalOverReader({
  children,
  request,
}: {
  children: ReactNode;
  request: ReactNode;
}) {
  const layer = useRef<HTMLDivElement>(null);
  useReaderCover(layer, approvalHost, APPROVAL_COVER);
  const bottom = `var(${APPROVAL_BOTTOM}, ${uiSize(48)})`;
  return (
    <Box
      {...{ [APPROVAL_HOST_ATTRIBUTE]: "" }}
      sx={{
        position: "relative",
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        display: "flex",
        flexDirection: "column",
      }}
    >
      {children}
      <Box
        ref={layer}
        sx={{
          position: "absolute",
          insetInline: 0,
          bottom,
          zIndex: 5,
          maxHeight: `calc(100% - ${bottom})`,
          overflowY: "auto",
          pointerEvents: "none",
          "& > *": { pointerEvents: "auto" },
        }}
      >
        {request}
      </Box>
    </Box>
  );
}

/**
 * A failure bar above the reader's control row, inside the reader so its
 * keyboard reaches Reload. In the flow below the reader it pushed that row up.
 */
export function StatusOverReader({ children }: { children: ReactNode }) {
  const layer = useRef<HTMLDivElement>(null);
  useReaderCover(layer, reader, STATUS_COVER);
  return (
    <Box
      ref={layer}
      sx={{
        position: "absolute",
        insetInline: 0,
        bottom: `var(--matrix-dock-clearance, ${uiSize(48)})`,
        zIndex: 3,
        // The bar's tint is translucent.
        bgcolor: tokenVar("surface.canvas"),
      }}
    >
      {children}
    </Box>
  );
}
