import { Box, ButtonBase, Stack, Typography } from "@mui/material";
import { useContext } from "react";
import {
  tokenVar,
  UI_BORDER,
  UI_RADIUS,
  UI_TYPE,
  UI_TYPOGRAPHY_VARIANTS,
  UI_WEIGHT,
  uiSize,
} from "../ui";
import { toolHeading } from "./presentation";
import type { ToolItem, ToolRun } from "./runs";
import { ToolInspectorDesktopLayout } from "./ToolLineLayoutControl";
import { DesktopToolStatusBadge, toolStatusLabel } from "./ToolStatusChip";

export function ToolDetailsRunCalls({
  run,
  runTitle,
  itemIndex,
  selectedKey,
  provider,
  select,
}: {
  run: ToolRun | undefined;
  runTitle: string | null;
  itemIndex: number;
  selectedKey: string;
  provider: string;
  select: (tool: ToolItem) => void;
}): React.JSX.Element | null {
  const desktop = useContext(ToolInspectorDesktopLayout);
  if (!run || run.tools.length <= 1) return null;
  return (
    <Box
      aria-label={`${runTitle ?? "MCP"} run with ${run.tools.length} calls`}
      sx={{
        overflow: "hidden",
        ...(desktop
          ? {
              border: UI_BORDER.subtle,
              borderRadius: `${UI_RADIUS.panel}px`,
              bgcolor: tokenVar("surface.canvas"),
            }
          : { border: 1, borderColor: "divider", borderRadius: 1.5, bgcolor: "action.hover" }),
      }}
    >
      <Stack
        direction="row"
        alignItems="baseline"
        justifyContent="space-between"
        sx={
          desktop
            ? {
                minHeight: uiSize(28),
                alignItems: "center",
                px: uiSize(10),
                py: uiSize(4),
                gap: uiSize(8),
                bgcolor: tokenVar("surface.subtle"),
                borderBottom: UI_BORDER.subtle,
              }
            : { px: 1.25, pt: 0.875, pb: 0.5 }
        }
      >
        <Typography
          variant="caption"
          sx={
            desktop
              ? { ...UI_TYPOGRAPHY_VARIANTS.overline, color: tokenVar("text.muted") }
              : { color: "text.secondary", fontWeight: 700 }
          }
        >
          {runTitle}
        </Typography>
        <Typography
          variant="caption"
          sx={{
            ...(desktop
              ? {
                  ...UI_TYPOGRAPHY_VARIANTS.mono,
                  fontSize: UI_TYPE.xs,
                  color: tokenVar("text.muted"),
                  flexShrink: 0,
                }
              : { color: "text.disabled" }),
            fontVariantNumeric: "tabular-nums",
          }}
        >
          {itemIndex + 1} / {run.tools.length} calls
        </Typography>
      </Stack>
      <Stack sx={desktop ? { p: uiSize(4), gap: uiSize(2) } : { pb: 0.375 }}>
        {run.tools.map((tool, callIndex) => (
          <ToolDetailsRunCallRow
            key={tool.key}
            tool={tool}
            callIndex={callIndex}
            selected={tool.key === selectedKey}
            provider={provider}
            desktop={desktop}
            select={select}
          />
        ))}
      </Stack>
    </Box>
  );
}

function ToolDetailsRunCallRow({
  tool,
  callIndex,
  selected,
  provider,
  desktop,
  select,
}: {
  tool: ToolItem;
  callIndex: number;
  selected: boolean;
  provider: string;
  desktop: boolean;
  select: (tool: ToolItem) => void;
}): React.JSX.Element {
  const callHeading = toolHeading({
    provider,
    toolName: tool.toolName,
    kind: tool.toolKind,
    title: tool.title,
    rawInput: tool.rawInput,
  });
  return (
    <ButtonBase
      aria-current={selected ? "step" : undefined}
      title={desktop ? callHeading : undefined}
      onClick={(): void => select(tool)}
      sx={{
        width: "100%",
        minHeight: desktop ? uiSize(28) : 42,
        px: desktop ? uiSize(6) : 1.25,
        display: "grid",
        gridTemplateColumns: desktop
          ? `${uiSize(20)} minmax(0, 1fr) auto`
          : "20px minmax(0, 1fr) auto",
        gap: desktop ? uiSize(6) : 0.75,
        alignItems: "center",
        textAlign: "left",
        ...(desktop
          ? {
              borderRadius: `${UI_RADIUS.inset}px`,
              border: `1px solid ${selected ? tokenVar("accent.border") : "transparent"}`,
              bgcolor: selected ? tokenVar("accent.bg") : "transparent",
              "&:hover": {
                bgcolor: selected ? tokenVar("accent.bg") : tokenVar("element.hover"),
              },
              "&:focus-visible": { outline: UI_BORDER.focus, outlineOffset: -1 },
            }
          : { bgcolor: selected ? "action.selected" : "transparent" }),
      }}
    >
      <Typography
        variant="caption"
        sx={(desktop
            ? {
                ...UI_TYPOGRAPHY_VARIANTS.mono,
                fontSize: UI_TYPE.xs,
                color: selected ? tokenVar("accent.fg") : tokenVar("text.muted"),
                fontVariantNumeric: "tabular-nums",
              }
            : { color: selected ? "primary.main" : "text.disabled", fontWeight: 700 })}
      >
        {callIndex + 1}
      </Typography>
      <Typography
        variant="body2"
        noWrap
        sx={
          desktop
            ? {
                ...UI_TYPOGRAPHY_VARIANTS.caption,
                color: selected ? tokenVar("accent.fg") : tokenVar("text.primary"),
                fontWeight: selected ? UI_WEIGHT.heading : UI_WEIGHT.medium,
              }
            : { fontWeight: selected ? 700 : 500 }
        }
      >
        {callHeading}
      </Typography>
      {desktop ? (
        <DesktopToolStatusBadge status={tool.status} />
      ) : (
        <Typography
          variant="caption"
          sx={{
            color:
              tool.status === "failed"
                ? "error.main"
                : tool.status === "in_progress" || tool.status === "pending"
                  ? "warning.main"
                  : "text.disabled",
          }}
        >
          {toolStatusLabel(tool.status)}
        </Typography>
      )}
    </ButtonBase>
  );
}
