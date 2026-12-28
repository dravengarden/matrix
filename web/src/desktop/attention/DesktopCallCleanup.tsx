import { DeleteSweepOutlined } from "@mui/icons-material";
import { ScrollEdges } from "@cowboy/app-shell";
import { Box, Checkbox, FormControlLabel, Stack } from "@mui/material";
import type { ManagedCallSummary } from "../../managedCalls";
import { ConfirmSheet } from "../../Sheet";
import { ServiceGate } from "../../service/ServiceGate";
import { ChromeAction, Text, uiSize } from "../../ui";
import { useDesktopCallCleanupController } from "./useDesktopCallCleanupController";

export function DesktopCallCleanup({
  parent,
  calls,
  onChange,
}: {
  parent: string;
  calls: readonly ManagedCallSummary[];
  onChange: () => void;
}) {
  const controller = useDesktopCallCleanupController(parent, calls, onChange);
  return (
    <ServiceGate fn="call.clear" session={parent}>
      <DesktopCallCleanupView controller={controller} />
    </ServiceGate>
  );
}

export function DesktopCallCleanupView({
  controller,
}: {
  controller: ReturnType<typeof useDesktopCallCleanupController>;
}) {
  const { selected, rows, busy } = controller;
  return (
    <Stack spacing={0.5} alignItems="flex-start">
      <ChromeAction
        label="Clear ended calls…"
        text="Clear ended calls…"
        icon={<DeleteSweepOutlined />}
        opens
        disabled={!controller.canOpen}
        onClick={controller.onOpen}
      />
      {controller.error && !controller.open ? (
        <Box role="alert">
          <Text role="caption" tone="error">
            {controller.error}
          </Text>
        </Box>
      ) : null}
      <ConfirmSheet
        open={controller.open}
        onClose={controller.onClose}
        title="Clear calls from this list?"
        confirm={{
          label: `Clear ${selected.length}`,
          color: "error",
          busy,
          disabled: selected.length === 0,
          onConfirm: controller.onConfirm,
        }}
      >
        <Stack spacing={1}>
          <Text role="body">
            Only selected ended calls leave this list. Results and call receipts are retained; code
            and the parent session stay intact.
          </Text>
          <FormControlLabel
            label="Select all ended calls shown"
            control={
              <Checkbox
                disabled={busy}
                checked={rows.length > 0 && selected.length === rows.length}
                indeterminate={selected.length > 0 && selected.length !== rows.length}
                onChange={(_, checked) => controller.onSelectAll(checked)}
              />
            }
          />
          <Stack sx={{ maxHeight: "40vh", overflowY: "auto" }}>
            {rows.map((row) => (
              <FormControlLabel
                key={row.id}
                label={
                  <Stack sx={{ py: uiSize(3) }}>
                    <Text role="body">{row.title}</Text>
                    <Text role="caption" tone="secondary">
                      {row.detail}
                    </Text>
                  </Stack>
                }
                control={
                  <Checkbox
                    disabled={busy}
                    checked={selected.includes(row.id)}
                    onChange={(_, checked) => controller.onSelect(row.id, checked)}
                  />
                }
              />
            ))}
            <ScrollEdges />
          </Stack>
          {controller.error ? (
            <Box role="alert">
              <Text role="caption" tone="error">
                {controller.error}
              </Text>
            </Box>
          ) : null}
        </Stack>
      </ConfirmSheet>
    </Stack>
  );
}
