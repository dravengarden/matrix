import { Box } from "@mui/material";
import { lazy, Suspense } from "react";
import { Sheet } from "../Sheet";
import { leaveBrowserWorkspace, useBrowserRoute } from "./route";

const StandaloneBrowserTile = lazy(() => import("./StandaloneBrowserTile"));

/** Mobile has no Desktop workspace panes. Present the same routed browser
 * above the current session, with the viewer owning gestures inside the sheet. */
export function MobileBrowserRoute() {
  const id = useBrowserRoute();
  if (!id) return null;
  return (
    <Sheet
      open
      onClose={leaveBrowserWorkspace}
      title="Browser"
      cover
      fill
      forceSheet
      portal
      hideMobileTitle
      mobileDismiss="none"
    >
      <Box
        sx={{
          display: "flex",
          flex: 1,
          minHeight: 0,
          pt: "var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance, env(safe-area-inset-top, 0px)))",
        }}
      >
        <Suspense fallback={null}>
          <StandaloneBrowserTile key={id} id={id} />
        </Suspense>
      </Box>
    </Sheet>
  );
}
