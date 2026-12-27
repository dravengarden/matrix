import { heldReason } from "../service/serviceFunctions";
import { UnavailableBtwButton } from "./UnavailableBtwButton";
import { QuestionAnswerOutlined } from "@mui/icons-material";
import { Badge, Box, IconButton } from "@mui/material";
import { useRef } from "react";
import { Sheet } from "../Sheet";
import { useBtwCaps } from "./useBtwSession";
import { openBtw } from "./btwActions";
import { BTW_TITLE, BtwBody, BtwClear, BtwInput } from "./BtwContent";
import { minimizeBtw, useBtw } from "./btwStore";

export function MobileBtwButton({ id, beforeOpen }: { id: string; beforeOpen: () => void }) {
  const supported = useBtwCaps(id)?.supported;
  const state = useBtw(id);
  const held = heldReason("composer.sideQuestion", id);
  if (!held && supported === false) return <UnavailableBtwButton mobile />;
  if (!held && supported !== true) return null;
  return (
    <IconButton
      aria-label="Ask a side question"
      sx={{ width: 44, height: 44, flexShrink: 0 }}
      onClick={() => {
        beforeOpen();
        openBtw(id);
      }}
    >
      <Badge
        variant="dot"
        color="primary"
        invisible={!state?.activeRequest && !state?.exchanges.length && !state?.failed}
      >
        <QuestionAnswerOutlined fontSize="small" />
      </Badge>
    </IconButton>
  );
}

/** The answers scroll above the input, like the conversation behind it. The
 * sheet closes by its button, the scrim, a drag or Escape; the question stays. */
export function MobileBtwSheet({ id }: { id: string }) {
  const state = useBtw(id);
  const scroll = useRef<HTMLDivElement>(null);
  if (!state) return null;
  return (
    <Sheet
      portal
      forceSheet
      fill
      cardHeight="max(64dvh, 420px)"
      open={state.open}
      title={BTW_TITLE}
      mobileDismiss="header"
      headerActions={<BtwClear mobile id={id} state={state} />}
      actions={<BtwInput mobile id={id} state={state} />}
      onClose={() => minimizeBtw(id)}
    >
      <Box sx={{ display: "flex", flexDirection: "column", height: "100%", mx: -2.25 }}>
        <BtwBody mobile id={id} state={state} scroll={scroll} />
      </Box>
    </Sheet>
  );
}
