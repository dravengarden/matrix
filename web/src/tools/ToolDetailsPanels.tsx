import { CheckOutlined, ContentCopyOutlined } from "@mui/icons-material";
import { ScrollEdges } from "@cowboy/app-shell";
import { Box, ButtonBase, Skeleton, Stack, Typography } from "@mui/material";
import { type ReactNode, type RefObject, useEffect, useState } from "react";
import { copyText } from "../clipboard";
import { glyphSize } from "../surface/desktopSize";
import {
  Action,
  LoadingSurface,
  type MatrixUiTokens,
  SkeletonLine,
  StatusDot,
  Text,
  UI_FONT_FAMILY,
  UI_ICON,
  UI_MOTION,
  UI_RADIUS,
  UI_TYPE,
  UI_TYPOGRAPHY_VARIANTS,
  UI_WEIGHT,
  uiSize,
  useUiTokens,
} from "../ui";
import { CodeView, Labeled } from "./blocks";
import { desktopToolSegmentsSx, ToolInspectorDesktopLayout } from "./ToolLineLayoutControl";
import {
  mcpIdentity,
  mcpPresentationIdentity,
  toolCopyText,
  toolHeading,
  toolTypeName,
  toolVariantLabel,
} from "./presentation";
import { ToolBody, type ToolCtx } from "./registry";
import type { ToolItem, ToolRun } from "./runs";
import { ShellCommandPreview } from "./ShellCommandPreview";
import { extractRawShellCommand } from "./shellPreview";
import {
  DesktopToolStatusBadge,
  historyStatusIcon,
  historyStatusTone,
  toolStatusLabel,
} from "./ToolStatusChip";
import { toolIcon } from "./ToolTranscriptContext";

type ToolDetailsFormatProps = {
  item: ToolItem;
  ctx: ToolCtx;
  raw: boolean;
  rawOnly: boolean;
  running: boolean;
  desktop: boolean;
  detailReady: boolean;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  onToggleRaw: (isRaw: boolean) => void;
  currentRef?: RefObject<HTMLDivElement | null> | undefined;
};

export function ToolDetailsFormatBody(props: ToolDetailsFormatProps): React.JSX.Element {
  if (props.desktop)
    return (
      <ToolInspectorDesktopLayout.Provider value={true}>
        <DesktopToolDetailsFrame {...props} />
      </ToolInspectorDesktopLayout.Provider>
    );
  const { item, raw, rawOnly, provider, providerVersion, providerDigest, onToggleRaw } = props;
  return (
    <Box sx={{ borderTop: 1, borderColor: "divider", pt: 1 }}>
      {!rawOnly && (
        <Stack
          direction="row"
          alignItems="center"
          justifyContent="space-between"
          sx={{ mb: 0.75, flexWrap: "wrap", gap: 0.75 }}
        >
          <Typography variant="caption" color="text.disabled">
            {toolVariantLabel({
              provider,
              providerVersion,
              providerDigest,
              toolName: item.toolName,
              kind: item.toolKind,
              title: item.title,
              rawInput: item.rawInput,
            })}
          </Typography>
          <Stack direction="row" alignItems="center" spacing={0.25}>
            <Box
              role="group"
              aria-label="Tool detail view"
              sx={{
                display: "flex",
                p: 0.25,
                borderRadius: 1.25,
                bgcolor: "action.hover",
              }}
            >
              {[false, true].map((isRaw) => (
                <ButtonBase
                  key={String(isRaw)}
                  aria-pressed={raw === isRaw}
                  onClick={(): void => onToggleRaw(isRaw)}
                  sx={{
                    minHeight: 32,
                    "@media (pointer: coarse)": { minHeight: 44 },
                    px: 1,
                    borderRadius: 1,
                    fontSize: "0.6875rem",
                    fontWeight: raw === isRaw ? 700 : 500,
                    color: raw === isRaw ? "text.primary" : "text.disabled",
                    bgcolor: raw === isRaw ? "background.paper" : "transparent",
                    boxShadow: raw === isRaw ? 1 : 0,
                  }}
                >
                  {isRaw ? "Raw" : "Formatted"}
                </ButtonBase>
              ))}
            </Box>
          </Stack>
        </Stack>
      )}
      <ToolDetailsContent {...props} />
    </Box>
  );
}

function ToolDetailsContent({
  item,
  ctx,
  raw,
  rawOnly,
  running,
  desktop,
  detailReady,
}: ToolDetailsFormatProps): React.JSX.Element {
  const Label = desktop ? DesktopCodeSection : Labeled;
  return !detailReady ? (
    // Keep the shared 16px-root reading scale on Mobile; Desktop's
    // placeholders follow the same v4 unit as the frame around them.
    <LoadingSurface name="tool_details">
      <Stack
        spacing={desktop ? 0 : 0.75}
        sx={desktop ? { gap: uiSize(6) } : undefined}
        role="status"
        aria-label="Loading tool details"
      >
        {["92%", "78%", "86%"].map((width) =>
          desktop ? (
            <SkeletonLine key={width} width={width} />
          ) : (
            <Skeleton
              key={width}
              aria-hidden
              variant="rounded"
              animation="wave"
              width={width}
              height={glyphSize(12)}
              sx={{ borderRadius: `${UI_RADIUS.inset}px`, flexShrink: 0 }}
            />
          ),
        )}
      </Stack>
    </LoadingSurface>
  ) : raw ? (
    <Stack spacing={desktop ? 0 : 1} sx={desktop ? { gap: uiSize(8) } : undefined}>
      {item.rawInput !== undefined && (
        <Label label="Input">
          <CodeView
            code={JSON.stringify(item.rawInput, null, 2) ?? String(item.rawInput)}
            lang="json"
            maxHeight={desktop ? 640 : 360}
            touchWrap={!rawOnly}
          />
        </Label>
      )}
      {item.content !== undefined && (
        <Label label="Output">
          <CodeView
            code={JSON.stringify(item.content, null, 2) ?? String(item.content)}
            lang="json"
            maxHeight={desktop ? 640 : 360}
            touchWrap={!rawOnly}
          />
        </Label>
      )}
      {item.content === undefined && (
        <Typography variant="body2" color="text.secondary" role="status">
          {running ? "Waiting for tool result…" : "No result was recorded for this call."}
        </Typography>
      )}
    </Stack>
  ) : (
    <Box>
      <ToolBody key={item.key} ctx={ctx} />
    </Box>
  );
}

function DesktopCodeSection({
  label,
  children,
}: {
  label: string;
  children: ReactNode;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      data-ui-tool-code-frame={label.toLowerCase()}
      sx={{
        minWidth: 0,
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.inset}px`,
      }}
    >
      <Box
        sx={{
          px: uiSize(8),
          py: uiSize(5),
          bgcolor: tokens.surface.subtle,
          borderBottom: `1px solid ${tokens.border.subtle}`,
        }}
      >
        <Text role="overline" tone="muted">
          {label}
        </Text>
      </Box>
      {children}
    </Box>
  );
}

// The production tool registry keeps ownership of ShellCommandView, its
// formatter, line layout, fold/copy actions and typed provider results.
// Skin its labelled tool sections by their existing control groups *only*
// inside this Desktop canvas; never change the Mobile reader's controls.
const BLOCK_HEADER =
  ".MuiStack-root:first-child:has(> .MuiTypography-caption:first-child):has([aria-label$=' line layout'], [aria-label*=' line layout:'], [aria-label='Shell command presentation'], button[aria-label^='Copy '], button[aria-label$=' copied'])";
function desktopDetailStyles(tokens: MatrixUiTokens) {
  return {
    [`& .MuiBox-root:has(> ${BLOCK_HEADER})`]: {
      minWidth: 0,
      border: `1px solid ${tokens.border.subtle}`,
      borderRadius: `${UI_RADIUS.inset}px`,
      bgcolor: tokens.surface.canvas,
    },
    [`& ${BLOCK_HEADER}`]: {
      minHeight: uiSize(28),
      px: uiSize(8),
      py: uiSize(2),
      mb: 0,
      bgcolor: tokens.surface.subtle,
      borderBottom: `1px solid ${tokens.border.subtle}`,
    },
    [`& ${BLOCK_HEADER} > .MuiTypography-caption:first-child`]: {
      ...UI_TYPOGRAPHY_VARIANTS.overline,
      color: tokens.text.muted,
    },
    "& button[aria-label^='Copy '].MuiIconButton-root, & .MuiIconButton-root[aria-label$=' copied']":
      {
        width: uiSize(28),
        height: uiSize(28),
        borderRadius: `${UI_RADIUS.inset}px`,
        "& .MuiSvgIcon-root": { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm },
      },
  } as const;
}

function ToolPayloadCopy({ item, raw }: { item: ToolItem; raw: boolean }): React.JSX.Element {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const id = globalThis.setTimeout(() => setCopied(false), 1400);
    return () => globalThis.clearTimeout(id);
  }, [copied]);
  return (
    <Box title={copied ? "Copied" : "Copy tool payload"}>
      <Action
        variant="subtle"
        iconOnly
        ariaLabel={copied ? "Tool payload copied" : "Copy tool payload"}
        sx={{
          "& .MuiSvgIcon-root": { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm },
        }}
        icon={copied ? <CheckOutlined /> : <ContentCopyOutlined />}
        onClick={() => {
          // Serialize only on demand, not while the live result/skeleton is
          // rendering. Raw retains the actual ACP envelope and missing fields.
          const text = raw
            ? JSON.stringify(
                {
                  tool: item.toolName,
                  status: item.status,
                  input: item.rawInput,
                  output: item.content,
                },
                null,
                2,
              )
            : toolCopyText(item);
          void copyText(text).then((ok) => {
            if (ok) setCopied(true);
          });
        }}
      />
    </Box>
  );
}

function DesktopToolDetailsFrame(props: ToolDetailsFormatProps): React.JSX.Element {
  const tokens = useUiTokens();
  const { item, raw, rawOnly, currentRef, onToggleRaw, provider, providerVersion, providerDigest } =
    props;
  const mcp = mcpIdentity(item.toolName, item.rawInput, item.title);
  const variant = toolVariantLabel({
    provider,
    providerVersion,
    providerDigest,
    toolName: item.toolName,
    kind: item.toolKind,
    title: item.title,
    rawInput: item.rawInput,
  });
  const identity = mcp ? mcpPresentationIdentity(mcp) : null;
  const label = identity
    ? identity.replace(":", " · ")
    : toolTypeName(provider, item.toolName, item.toolKind);
  const fullLabel = identity ? `${variant} · ${identity.split(":")[1]}` : variant;
  return (
    <Box
      ref={currentRef}
      data-ui-tool-detail={item.key}
      sx={{
        flex: "1 0 auto",
        minWidth: 0,
        display: "flex",
        flexDirection: "column",
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.panel}px`,
        bgcolor: tokens.surface.canvas,
        // Clip paint, not the shared fold toolbar's sticky scroll container.
        overflow: "clip",
        ...desktopDetailStyles(tokens),
      }}
    >
      <Box
        data-ui-tool-detail-header=""
        sx={{
          minHeight: uiSize(28),
          px: uiSize(10),
          py: uiSize(3),
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: uiSize(8),
          flexWrap: "wrap",
          bgcolor: tokens.surface.subtle,
          borderBottom: `1px solid ${tokens.border.subtle}`,
        }}
      >
        <Stack
          direction="row"
          alignItems="center"
          sx={{ flex: 1, minWidth: uiSize(90), gap: uiSize(6) }}
        >
          <Box
            sx={{
              display: "inline-flex",
              flexShrink: 0,
              "& .MuiSvgIcon-root": { fontSize: UI_ICON.md, width: UI_ICON.md, height: UI_ICON.md },
              color: tokens.text.muted,
            }}
          >
            {toolIcon(mcp ? "mcp" : item.toolKind, true)}
          </Box>
          <Box title={fullLabel} sx={{ minWidth: 0 }}>
            <Text role="mono" tone="secondary" truncate sx={{ fontSize: UI_TYPE.sm }}>
              {label}
            </Text>
          </Box>
          <DesktopToolStatusBadge status={item.status} />
        </Stack>
        <Stack direction="row" alignItems="center" sx={{ flexShrink: 0, gap: uiSize(4) }}>
          {!rawOnly && (
            <Box role="group" aria-label="Tool detail view" sx={desktopToolSegmentsSx}>
              {[false, true].map((isRaw) => (
                <ButtonBase
                  key={String(isRaw)}
                  aria-pressed={raw === isRaw}
                  onClick={() => onToggleRaw(isRaw)}
                >
                  {isRaw ? "Raw" : "Formatted"}
                </ButtonBase>
              ))}
            </Box>
          )}
          <ToolPayloadCopy key={item.key} item={item} raw={raw} />
        </Stack>
      </Box>
      <Box sx={{ p: uiSize(8), minWidth: 0, flex: 1 }}>
        <ToolDetailsContent {...props} />
      </Box>
    </Box>
  );
}

function ToolDetailsHistoryRow({
  run,
  index,
  active,
  provider,
  onSelect,
}: {
  run: ToolRun;
  index: number;
  active: boolean;
  provider: string;
  onSelect: (tool: ToolItem) => void;
}): React.JSX.Element | null {
  const tokens = useUiTokens();
  const tool = run.tools[0];
  if (!tool) return null;
  const heading = toolHeading({
    provider,
    toolName: tool.toolName,
    kind: tool.toolKind,
    title: tool.title,
    rawInput: tool.rawInput,
  });
  const name = run.server ? heading : toolTypeName(provider, tool.toolName, tool.toolKind);
  const shell =
    !run.server && tool.toolKind === "execute" ? extractRawShellCommand(tool.rawInput) : null;
  const summary = shell
    ? ""
    : toolCopyText({ title: tool.title, toolName: tool.toolName, rawInput: tool.rawInput })
        .split("\n", 1)[0]
        ?.replace(/\s+/g, " ")
        .trim() || heading;
  const tone = historyStatusTone(tool.status);
  const StatusIcon = historyStatusIcon(tone);
  return (
    <ButtonBase
      data-tool-run-index={index}
      data-ui-inspector-tool-row={run.key}
      data-ui-inspector-selected={active ? "true" : "false"}
      aria-current={active ? "step" : undefined}
      title={heading}
      onClick={() => onSelect(tool)}
      sx={{
        width: "100%",
        minHeight: uiSize(36),
        px: uiSize(8),
        py: uiSize(6),
        display: "flex",
        alignItems: "flex-start",
        gap: uiSize(7),
        textAlign: "left",
        borderRadius: `${UI_RADIUS.inset}px`,
        bgcolor: active ? tokens.accent.softBg : "transparent",
        border: `1px solid ${active ? tokens.accent.softBorder : "transparent"}`,
        transition: `background-color ${UI_MOTION.instant}`,
        "&:hover": { bgcolor: active ? tokens.accent.softBg : tokens.surface.hover },
        "&:focus-visible": { outline: `2px solid ${tokens.border.focus}`, outlineOffset: -2 },
      }}
    >
      <StatusIcon
        sx={{
          mt: uiSize(2),
          fontSize: UI_ICON.md,
          width: UI_ICON.md,
          height: UI_ICON.md,
          flexShrink: 0,
          color: tokens.tones[tone].fg,
        }}
      />
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Box
          sx={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: uiSize(4),
            minWidth: 0,
          }}
        >
          <Text
            role="caption"
            tone={active ? "accent" : "primary"}
            weight={active ? UI_WEIGHT.heading : UI_WEIGHT.strong}
            truncate
          >
            {name}
            {run.tools.length > 1 ? ` · ${run.tools.length} calls` : ""}
          </Text>
          <StatusDot tone={tone} size={5} label={toolStatusLabel(tool.status)} />
        </Box>
        {shell ? (
          <ShellCommandPreview command={shell} maxLines={2} fontSize={UI_TYPE.xs} />
        ) : (
          <Text
            role="micro"
            tone="muted"
            truncate
            sx={{ fontFamily: UI_FONT_FAMILY.mono, fontSize: UI_TYPE.xs }}
          >
            {summary}
          </Text>
        )}
      </Box>
    </ButtonBase>
  );
}

export function ToolDetailsHistoryRail({
  historyRef,
  runs,
  runIndex,
  historyComplete,
  provider,
  onSelect,
}: {
  historyRef: RefObject<HTMLElement | null>;
  runs: ToolRun[];
  runIndex: number;
  historyComplete: boolean;
  provider: string;
  onSelect: (tool: ToolItem) => void;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      component="nav"
      ref={historyRef}
      aria-label="Tool run history"
      data-ui-inspector-rail="true"
      sx={{
        minWidth: 0,
        minHeight: 0,
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
        borderRight: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.subtle,
        userSelect: "none",
      }}
    >
      <Box
        sx={{
          flexShrink: 0,
          px: uiSize(12),
          py: uiSize(9),
          bgcolor: tokens.surface.subtle,
          borderBottom: `1px solid ${tokens.border.subtle}`,
        }}
      >
        <Text role="overline" tone="muted" as="div">
          Tools ({runs.length}
          {historyComplete ? "" : "+"})
        </Text>
        <Text role="micro" tone="muted">
          Runs · oldest first
        </Text>
      </Box>
      <Box
        data-ui-inspector-rail-scroll=""
        sx={{
          flex: 1,
          minHeight: 0,
          minWidth: 0,
          overflowY: "auto",
          overflowX: "hidden",
          // Reveal a newly selected run clear of the bottom scroll hint.
          scrollPaddingTop: uiSize(6),
          scrollPaddingBottom: "16px",
        }}
      >
        <Box sx={{ display: "flex", flexDirection: "column", gap: uiSize(3), p: uiSize(6) }}>
          {runs.map((run, index) => (
            <ToolDetailsHistoryRow
              key={run.key}
              run={run}
              index={index}
              active={index === runIndex}
              provider={provider}
              onSelect={onSelect}
            />
          ))}
        </Box>
        <ScrollEdges top={false} />
      </Box>
    </Box>
  );
}
