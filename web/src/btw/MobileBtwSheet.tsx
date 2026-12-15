import { QuestionAnswerOutlined } from "@mui/icons-material";
import { Badge, Box, Button, GlobalStyles, IconButton } from "@mui/material";
import { useRef, useState } from "react";
import { Sheet } from "../Sheet";
import { useBtwCaps } from "./useBtwSession";
import { openBtw } from "./btwActions";
import { BtwActions, BtwBody, BtwInput } from "./BtwContent";
import { minimizeBtw, useBtw } from "./btwStore";

export function MobileBtwButton({ id, beforeOpen }: { id: string; beforeOpen: () => void }) {
  const supported = useBtwCaps(id)?.supported;
  const state = useBtw(id);
  if (supported !== true) return null;
  return (
    <IconButton
      aria-label="Ask BTW"
      sx={{ width: 44, height: 44, flexShrink: 0 }}
      onClick={() => {
        beforeOpen();
        openBtw(id);
      }}
    >
      <Badge
        variant="dot"
        color="primary"
        invisible={!state?.activeRequest && !state?.exchanges.length}
      >
        <QuestionAnswerOutlined fontSize="small" />
      </Badge>
    </IconButton>
  );
}

export function MobileBtwSheet({ id }: { id: string }) {
  const state = useBtw(id);
  const scroll = useRef<HTMLDivElement>(null);
  const [expanded, setExpanded] = useState(false);
  if (!state) return null;
  const height = `min(${expanded ? "88dvh" : "58dvh"}, calc(96dvh - var(--kb-inset, 0px)))`;
  return (
    <>
      {/* The content detent keeps the transcript visible. Lift just this
          sheet above an overlay keyboard and let the answers own scrolling. */}
      <GlobalStyles
        styles={{
          "[data-detent-sheet]:has([data-btw-header])": {
            height,
            bottom: "var(--kb-inset, 0px)",
            borderRadius: "12px 12px 0 0",
            "& > div:has(> div > [data-btw-body])": {
              flex: 1,
              overflow: "hidden",
              display: "flex",
              paddingBottom: 0,
              "& > div:has(> [data-btw-body])": {
                display: "flex",
                width: "100%",
                minHeight: 0,
                padding: 0,
              },
            },
          },
        }}
      />
      <Sheet
        portal
        forceSheet
        detent
        maxHeight={height}
        peekDetent={false}
        open={state.open}
        title="BTW"
        mobileDismiss="none"
        floatingActions={false}
        onClose={() => minimizeBtw(id)}
        denseHeader={
          <Box
            data-btw-header=""
            sx={{ display: "flex", alignItems: "center", gap: 0.5, px: 1, pt: 0.5 }}
          >
            <strong>BTW</strong>
            <Box
              role="status"
              sx={{
                flex: 1,
                fontSize: "0.75rem",
                color: "text.secondary",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {state.activeRequest?.status ?? "Ready"}
            </Box>
            <Box sx={{ display: "flex" }} onPointerDown={(e) => e.stopPropagation()}>
              <Button size="small" sx={{ minHeight: 44 }} onClick={() => setExpanded(!expanded)}>
                {expanded ? "Shrink" : "Expand"}
              </Button>
              <BtwActions mobile id={id} state={state} />
              <Button
                size="small"
                sx={{ minHeight: 44, minWidth: 44 }}
                aria-label="Minimize BTW"
                onClick={() => minimizeBtw(id)}
              >
                −
              </Button>
            </Box>
          </Box>
        }
        footerDock={<BtwInput mobile id={id} state={state} />}
      >
        <BtwBody mobile id={id} state={state} scroll={scroll} />
      </Sheet>
    </>
  );
}
