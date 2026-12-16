import React, { useState } from "react";
import { Box, Chip, Stack, Typography } from "@mui/material";
import preview from "../../../.storybook/preview";
import {
  MessageBubble,
  StatusChip,
  ThoughtCard,
  ToolCard,
  WidgetCard,
  type RenderItem,
} from "@cowboy/web/components";
import { PROVIDER_MANIFESTS } from "../../fixtures/providers";

const FIXED_NOW = Date.UTC(2026, 11, 1, 13, 30, 0);

const TOOL_ITEMS: readonly Extract<RenderItem, { kind: "tool" }>[] = [
  {
    kind: "tool",
    key: "tool-shell-running",
    id: "tc-1",
    toolName: "Bash",
    toolKind: "execute",
    title: "nix develop -c just check-compact",
    status: "in_progress",
    rawInput: { command: "nix develop -c just check-compact" },
  },
  {
    kind: "tool",
    key: "tool-edit-done",
    id: "tc-2",
    toolName: "Edit",
    toolKind: "edit",
    title: "web/src/ProviderTranscript.tsx",
    status: "completed",
    rawInput: { path: "web/src/ProviderTranscript.tsx" },
    content: [{ type: "text", text: "Added pure manifest prop override to ProviderThoughtSteps." }],
  },
  {
    kind: "tool",
    key: "tool-test-failed",
    id: "tc-3",
    toolName: "Bash",
    toolKind: "execute",
    title: "bun test src/thoughtSurface.test.ts",
    status: "failed",
    rawInput: { command: "bun test src/thoughtSurface.test.ts" },
    content: [{ type: "text", text: "AssertionError: expected 12 to equal 18" }],
  },
];

function TranscriptShowcase({ desktop = false }: { desktop?: boolean }) {
  const [selectedTool, setSelectedTool] = useState<string | null>(null);
  const [widgetOpen, setWidgetOpen] = useState(false);

  return (
    <Box
      sx={{
        px: "var(--matrix-reading-padding, var(--cowboy-reading-padding, 8px))",
        py: 2,
        pt: "calc(var(--apple-safe-area-top, 0px) + 14px)",
        pb: "calc(var(--apple-safe-area-bottom, 0px) + 28px)",
        maxWidth: desktop ? 860 : 520,
        mx: "auto",
        display: "flex",
        flexDirection: "column",
        gap: 1.5,
      }}
    >
      <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap" useFlexGap>
        <Typography variant="subtitle2" fontWeight={700}>
          Matrix Transcript Primitives
        </Typography>
        <StatusChip label="Doing" color="primary" variant="outlined" />
        <StatusChip label="Done" color="success" variant="outlined" />
        <StatusChip label="Failed" color="error" variant="outlined" />
      </Stack>

      <MessageBubble
        role="user"
        provider="claude-code"
        desktop={desktop}
        chunks={[
          {
            type: "text",
            text: "Audit Matrix's frontend components, separate Cowboy-level from Provider-level surfaces, and wire up Storybook 11 CSF 4.",
          },
        ]}
      />

      <ThoughtCard
        provider="claude-code"
        manifest={PROVIDER_MANIFESTS.claudeCode}
        desktop={desktop}
        streaming
        sections={[
          "Inspected `components/app-shell/`, `components/provider-ui/`, and `web/src/` (~350 TSX modules).",
          "Verified Matrix Nix `cowboy-web-bundle` FOD boundary — isolating `storybook/` keeps release builds untouched.",
          "Building CSF 4 factories with real `MatrixThemeProvider` and real `plugins/*/provider.json` fixtures…",
        ]}
      />

      <Stack spacing={0.75}>
        {TOOL_ITEMS.map((item) => (
          <ToolCard
            key={item.key}
            item={item}
            desktop={desktop}
            selected={selectedTool === item.key}
            onOpen={(key) => setSelectedTool((prev) => (prev === key ? null : key))}
          />
        ))}
      </Stack>

      <MessageBubble
        role="assistant"
        provider="claude-code"
        desktop={desktop}
        streaming
        chunks={[
          {
            type: "text",
            text: [
              "Separated Matrix's design primitives into two clean layers:",
              "",
              "- **Cowboy-level**: neutral chrome, 50 Curlseal accents, Desktop Vim shortcuts, Mobile bottom docks & 1:1 swipe compositor.",
              "- **Provider-level**: pure-data `ProviderUiManifest` IR rendered by Matrix host components.",
            ].join("\n"),
          },
        ]}
      />

      <WidgetCard
        title="Release Verification Matrix"
        summary="3 platforms · 0 regressions"
        handle="verify-1"
        updatedAtMs={FIXED_NOW - 90_000}
        now={FIXED_NOW}
        desktop={desktop}
        open={widgetOpen}
        onOpen={() => setWidgetOpen((prev) => !prev)}
        foldHeight={widgetOpen ? null : 110}
      >
        <Stack spacing={1}>
          <Stack direction="row" spacing={1} useFlexGap flexWrap="wrap">
            <Chip size="small" color="success" label="iPhone 18 Pro · 402×874" />
            <Chip size="small" color="success" label="iPhone 17 · 402×874" />
            <Chip size="small" color="success" label='iPad Pro 11" · 834×1194' />
            <Chip size="small" color="primary" label="Desktop · Vim Cockpit" />
          </Stack>
          <Typography variant="caption" color="text.secondary">
            {widgetOpen
              ? "Inspector expanded: click header or Open button to collapse back to inline preview height."
              : "Click Open to toggle full unfolded widget height."}
          </Typography>
        </Stack>
      </WidgetCard>
    </Box>
  );
}

const meta = preview.meta({
  title: "Matrix/Transcript/Primitives",
  component: TranscriptShowcase,
  tags: ["autodocs"],
});

export default meta;

export const Default = meta.story({
  name: "Default",
  args: { desktop: false },
});

export const DesktopDensity = meta.story({
  name: "Desktop Density",
  args: { desktop: true },
  parameters: {
    appleDevice: {
      defaults: {
        device: "reset",
      },
    },
  },
});
