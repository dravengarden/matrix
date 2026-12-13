import { ContentCopyOutlined } from "@mui/icons-material";
import { Box } from "@mui/material";
import type { ReactNode } from "react";
import { EvidenceCard } from "../observability/DashboardPrimitives";
import { Action, Stack, StatusDot, Text, useUiTokens } from "../ui/primitives";
import { UI_FONT_FAMILY, UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import type { FleetOpsTone } from "./fleetOpsModel";
import type { FleetOpsClipboardActions } from "./useFleetOpsDashboard";

export function OpsPill({
  label,
  tone = "neutral",
  dot = false,
  mono = false,
}: {
  label: string;
  tone?: FleetOpsTone;
  dot?: boolean;
  mono?: boolean;
}) {
  const tokens = useUiTokens();
  const palette = tokens.tones[tone];
  return (
    <Box
      component="span"
      data-fleet-ops-pill={tone}
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: uiSize(5),
        minHeight: uiSize(20),
        px: uiSize(7),
        py: uiSize(2),
        borderRadius: `${UI_RADIUS.inset}px`,
        bgcolor: palette.bg,
        border: `1px solid ${palette.border}`,
        color: palette.fg,
        fontFamily: mono ? UI_FONT_FAMILY.mono : UI_FONT_FAMILY.ui,
        fontSize: UI_TYPE.xs,
        fontWeight: UI_WEIGHT.medium,
        lineHeight: 1.2,
        fontVariantNumeric: "tabular-nums",
        whiteSpace: "nowrap",
        flexShrink: 0,
      }}
    >
      {dot ? <StatusDot tone={tone} size={6} /> : null}
      <span>{label}</span>
    </Box>
  );
}

export function StatTile({
  label,
  value,
  tone = "neutral",
  caption,
}: {
  label: string;
  value: string | number;
  tone?: FleetOpsTone;
  caption?: string;
}) {
  const tokens = useUiTokens();
  const valueTone = tone === "neutral" ? "primary" : tone;
  return (
    <Box
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: uiSize(2),
        px: uiSize(10),
        py: uiSize(8),
        borderRadius: `${UI_RADIUS.control}px`,
        border: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.subtle,
        minWidth: 0,
      }}
    >
      <Text role="micro" tone="secondary" truncate>
        {label}
      </Text>
      <Text role="title" tone={valueTone} tabular sx={{ lineHeight: 1.2 }}>
        {value}
      </Text>
      {caption ? (
        <Text role="micro" tone="muted" truncate>
          {caption}
        </Text>
      ) : null}
    </Box>
  );
}

export function StatGrid({ children }: { children: ReactNode }) {
  return (
    <Box
      sx={{
        display: "grid",
        gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
        gap: uiSize(6),
        "@container fleet-ops (min-width: 580px)": {
          gridTemplateColumns: "repeat(4, minmax(0, 1fr))",
        },
        "@container fleet-ops (min-width: 820px)": {
          gridTemplateColumns: "repeat(6, minmax(0, 1fr))",
        },
      }}
    >
      {children}
    </Box>
  );
}

export function CopyCliSnippet({
  command,
  label = "Copy CLI",
  clipboard,
  compact,
}: {
  command: string;
  label?: string;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  const tokens = useUiTokens();
  const feedback = clipboard.feedback?.command === command ? clipboard.feedback : null;
  return (
    <Stack gap="xs" sx={{ minWidth: 0 }}>
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: uiSize(8),
          flexWrap: "wrap",
          px: uiSize(8),
          py: uiSize(5),
          borderRadius: `${UI_RADIUS.control}px`,
          border: `1px solid ${tokens.border.subtle}`,
          bgcolor: tokens.surface.inset,
          minWidth: 0,
        }}
      >
        <Text
          role="mono"
          as="code"
          tone="primary"
          sx={{
            fontSize: UI_TYPE.xs,
            overflowWrap: "anywhere",
            flex: 1,
            minWidth: 0,
          }}
        >
          {command}
        </Text>
        <Action
          variant="subtle"
          density={compact ? "touch" : "compact"}
          icon={<ContentCopyOutlined />}
          ariaLabel={`${label}: ${command}`}
          onClick={() => clipboard.copy(command)}
        >
          {label}
        </Action>
      </Box>
      {feedback ? (
        <Box role="status">
          <Text role="micro" tone={feedback.copied ? "secondary" : "error"}>
            {feedback.copied ? "Copied CLI command" : "Copy failed · copy manually"}
          </Text>
        </Box>
      ) : null}
    </Stack>
  );
}

export function EmptyProjection({
  title,
  description,
  command,
  clipboard,
  compact,
}: {
  title: string;
  description: string;
  command: string;
  clipboard: FleetOpsClipboardActions;
  compact: boolean;
}) {
  return (
    <EvidenceCard>
      <Stack gap="sm">
        <Text role="body" weight={UI_WEIGHT.strong}>
          {title}
        </Text>
        <Text role="caption" tone="secondary">
          {description}
        </Text>
        <CopyCliSnippet
          command={command}
          label="Copy CLI"
          clipboard={clipboard}
          compact={compact}
        />
      </Stack>
    </EvidenceCard>
  );
}

export function SectionHeading({
  title,
  count,
  subtitle,
}: {
  title: string;
  count: number;
  subtitle?: string;
}) {
  return (
    <Stack gap="xs">
      <Stack direction="row" align="center" justify="space-between" gap="sm" wrap>
        <Text role="overline" tone="secondary">
          {title}
        </Text>
        <OpsPill label={String(count)} tone="neutral" mono />
      </Stack>
      {subtitle ? (
        <Text role="micro" tone="muted">
          {subtitle}
        </Text>
      ) : null}
    </Stack>
  );
}
