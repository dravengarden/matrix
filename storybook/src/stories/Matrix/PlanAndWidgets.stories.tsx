import React, { useState } from "react";
import { Box, Button, Chip, Paper, Stack, Table, TableBody, TableCell, TableHead, TableRow, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  DesktopModal,
  DesktopModalBody,
  DesktopModalFooter,
  InfoRow,
  DesktopPanel,
  PlanDock,
  ShortcutKeycap,
  WidgetCard,
} from "@cowboy/web/components";
import type { PlanEntry } from "@cowboy/web/protocol";

const INITIAL_PLAN: PlanEntry[] = [
  { content: "Audit Matrix web/src TSX component purity", status: "completed", priority: "high" },
  { content: "Extract RunConfigurationDialogView, DesktopLeaderMenuView & SessionRowTitleView", status: "completed", priority: "high" },
  { content: "Decouple DeliveryPicker & SessionDestinationTree for Storybook 11", status: "completed", priority: "medium" },
  { content: "Wire PlanDock, Auth, and Provider Accounts into Storybook 11", status: "in_progress", priority: "high" },
  { content: "Run full just check-compact & live Chrome verification", status: "pending", priority: "medium" },
];

const FIXED_NOW = Date.UTC(2026, 11, 1, 13, 30, 0);

function PlanAndWidgetsDemo() {
  const [entries, setEntries] = useState<PlanEntry[]>(INITIAL_PLAN);
  const [dismissed, setDismissed] = useState(false);
  const [widgetOpen, setWidgetOpen] = useState(false);

  const advanceStep = () => {
    setDismissed(false);
    setEntries((prev) => {
      const idx = prev.findIndex((e) => e.status === "in_progress");
      if (idx === -1) return INITIAL_PLAN;
      return prev.map((entry, i) => {
        if (i === idx) return { ...entry, status: "completed" };
        if (i === idx + 1) return { ...entry, status: "in_progress" };
        return entry;
      });
    });
  };

  return (
    <Stack spacing={2.5} sx={{ p: 3, maxWidth: 880, mx: "auto" }}>
      <DesktopPanel
        label="Real PlanDock (Desktop & Mobile)"
        description="Collapsible pinned agent plan with aligned 22px chevron column, determinate progress bar, and dismiss/restore"
        actions={
          <Stack direction="row" spacing={1}>
            <Button size="small" variant="outlined" onClick={advanceStep}>
              Advance Step
            </Button>
            {dismissed && (
              <Button size="small" variant="contained" onClick={() => setDismissed(false)}>
                Restore Plan
              </Button>
            )}
          </Stack>
        }
      >
        <Stack spacing={1.5} sx={{ px: 1.5, pt: 1.25 }}>
          {!dismissed ? (
            <>
              <Paper variant="outlined" sx={{ overflow: "hidden" }}>
                <PlanDock
                  entries={entries}
                  desktop
                  shortcut={<ShortcutKeycap keyLabel="␣P" variant="context" />}
                  onDismiss={() => setDismissed(true)}
                />
              </Paper>
              <Box sx={{ maxWidth: 380 }}>
                <Typography variant="caption" color="text.secondary" sx={{ display: "block", mb: 0.5 }}>
                  Mobile PlanDock variant:
                </Typography>
                <PlanDock
                  entries={entries}
                  desktop={false}
                  onDismiss={() => setDismissed(true)}
                />
              </Box>
            </>
          ) : (
            <Typography variant="caption" color="text.secondary">
              Plan dismissed (click Restore Plan above to re-show).
            </Typography>
          )}
        </Stack>
      </DesktopPanel>

      <DesktopPanel
        label="Real WidgetCard"
        description="Published Matrix widget card with handle badge, relative age, inline height budget, and full-screen inspector trigger"
      >
        <Box sx={{ px: 1.5, pt: 1.25 }}>
          <WidgetCard
            title="Matrix UI Refactor Coverage"
            summary="Real production views exported via web/src/components/index.ts"
            handle="ui-coverage"
            updatedAtMs={FIXED_NOW - 120_000}
            now={FIXED_NOW}
            desktop
            open={widgetOpen}
            onOpen={() => setWidgetOpen(true)}
            foldHeight={220}
          >
            <Table size="small">
              <TableHead>
                <TableRow>
                  <TableCell>Batch</TableCell>
                  <TableCell>Key Production Views</TableCell>
                  <TableCell align="right">Status</TableCell>
                </TableRow>
              </TableHead>
              <TableBody>
                <TableRow>
                  <TableCell>Batch 1</TableCell>
                  <TableCell>RunConfigurationDialogView, DesktopLeaderMenuView, DesktopApprovalDockView, SessionRowTitleView</TableCell>
                  <TableCell align="right"><Chip size="small" label="Shipped" color="success" variant="outlined" /></TableCell>
                </TableRow>
                <TableRow>
                  <TableCell>Batch 2</TableCell>
                  <TableCell>Desktop/Mobile Code Review, DeliveryPicker, DesktopBrowserModal</TableCell>
                  <TableCell align="right"><Chip size="small" label="Shipped" color="success" variant="outlined" /></TableCell>
                </TableRow>
                <TableRow>
                  <TableCell>Batch 3</TableCell>
                  <TableCell>PlanDock, ProductLoginPage, PasskeyReauthLock, ProviderAccountIdentity, WidgetCard</TableCell>
                  <TableCell align="right"><Chip size="small" label="Active" color="primary" variant="outlined" /></TableCell>
                </TableRow>
              </TableBody>
            </Table>
          </WidgetCard>
        </Box>
      </DesktopPanel>

      <DesktopModal
        open={widgetOpen}
        onClose={() => setWidgetOpen(false)}
        title="Widget Inspector · #ui-coverage"
        description="Interactive coverage breakdown · cowboy web"
        width={720}
        footer={
          <DesktopModalFooter>
            <Button
              size="small"
              variant="contained"
              disableElevation
              onClick={() => setWidgetOpen(false)}
              endIcon={<ShortcutKeycap keyLabel="Esc" variant="modal" onPrimary />}
              sx={{ textTransform: "none", fontWeight: 600 }}
            >
              Close
            </Button>
          </DesktopModalFooter>
        }
      >
        <DesktopModalBody>
          <Stack spacing={1.5}>
            <InfoRow k="Widget ID" v="#ui-coverage · interactive-html" />
            <InfoRow k="Stories Verified" v="23 / 23 stories passing in dark & light themes" />
            <InfoRow k="Web Unit Suite" v="3,243 tests passed · 0 structure regressions" />
            <Typography variant="body2" color="text.secondary">
              Expanded widgets preserve their DOM state and focus ownership when promoted from a transcript card into the inspector modal.
            </Typography>
          </Stack>
        </DesktopModalBody>
      </DesktopModal>
    </Stack>
  );
}

const meta = preview.meta({
  title: "Matrix/Execution/Plan Dock & Widgets",
  parameters: { layout: "fullscreen" },
});

export const Default = meta.story({
  name: "Default",
  parameters: {
    appleDevice: { defaults: { device: "desktop", chrome: false, theme: "dark" } },
  },
  render: () => <PlanAndWidgetsDemo />,
});
