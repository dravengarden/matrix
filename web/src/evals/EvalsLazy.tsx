// Eager wrappers: the Desktop workspace tab body, the Mobile Settings route
// body and the Settings link. The workspace itself is a lazy chunk.
import { heldReason } from "../service/serviceFunctions";
import { InsightsOutlined } from "@mui/icons-material";
import { Box } from "@mui/material";
import { lazy, Suspense, useEffect } from "react";
import {
  openEvalsWorkspace,
  probeEvalsAvailability,
  useEvalsAvailability,
  evalsEntryHidden,
} from "./route";
import { Action, Stack, StatusGlyph, Text } from "../ui/primitives";

const EvalsWorkspaceHost = lazy(() => import("./EvalsWorkspaceHost"));

function Pending() {
  return (
    <Stack direction="row" align="center" gap="xs" sx={{ p: 2 }}>
      <StatusGlyph status="running" label="Loading Evals" />
      <Text role="caption" tone="secondary">
        Loading Evals…
      </Text>
    </Stack>
  );
}

/** The Desktop `evals` workspace tab. */
export function EvalsWorkspaceTab() {
  return (
    <Box
      data-cockpit-standalone
      data-workspace-evals
      sx={{
        flex: 1,
        display: "flex",
        flexDirection: "column",
        minWidth: 0,
        minHeight: 0,
        overflow: "hidden",
      }}
    >
      <Suspense fallback={<Pending />}>
        <EvalsWorkspaceHost />
      </Suspense>
    </Box>
  );
}

/** The Mobile Settings › Evals route: the same view, single column. */
export function MobileEvalsRoute() {
  return (
    <Suspense fallback={<Pending />}>
      <EvalsWorkspaceHost compact />
    </Suspense>
  );
}

function openFromSettings() {
  openEvalsWorkspace();
  // Leave Settings the way its own Close button does, revealing the tab.
  document
    .querySelector<HTMLElement>(
      '[aria-label="Close settings (Esc)"], [aria-label="Close settings"]',
    )
    ?.click();
}

/** "Open Evals" in Settings › Observability & Performance (Desktop). Hidden
 * once a read shows evals mode off or operator-only access. */
export function OpenEvalsLink() {
  const availability = useEvalsAvailability();
  useEffect(() => {
    if (!heldReason("page.evals")) probeEvalsAvailability();
  }, []);
  if (evalsEntryHidden(availability)) return null;
  return (
    <Stack direction="row" align="center" justify="space-between" gap="sm" wrap>
      <Text role="caption" tone="secondary">
        Metric scorecard, explorer and data health for evaluation facts.
      </Text>
      <Action
        variant="secondary"
        icon={<InsightsOutlined />}
        onClick={openFromSettings}
        dataAttributes={{ "data-open-evals": "" }}
      >
        Open Evals
      </Action>
    </Stack>
  );
}
