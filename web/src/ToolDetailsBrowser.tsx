import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Box, IconButton, Stack, Tooltip, Typography } from "@mui/material";
import { useToolDetailsKeyboard } from "./toolDetailsKeyboard";
import { Close, MyLocation, NavigateBefore, NavigateNext } from "@mui/icons-material";
import { type ToolCtx } from "./tools/registry";
import { providerName, toolCopyText, toolHeading, toolUsesRawOnly } from "./tools/presentation";
import { resultText } from "./tools/result";
import { type ToolItem, type ToolRun } from "./tools/runs";
import { type RenderItem } from "./derive";
import { ToolStatusChip } from "./tools/ToolStatusChip";
import { FloatingActionIsland } from "@cowboy/app-shell";
import { Sheet } from "./Sheet";
import { uiSize } from "./ui";
import { scrollableAncestor, useToolDetailReveal } from "./useToolDetailReveal";

export { scrollableAncestor };
export {
  type FollowingToolPhase,
  nextToolArrival,
  type ToolContextBlock,
  toolContextBlocks,
  toolIcon,
  ToolTranscriptContext,
} from "./tools/ToolTranscriptContext";
import { ToolDetailsDesktopDialog } from "./tools/ToolDetailsDesktopDialog";
import { ToolDetailsRunCalls } from "./tools/ToolDetailsRunCalls";
import { ToolDetailsFormatBody, ToolDetailsHistoryRail } from "./tools/ToolDetailsPanels";
import { toolIcon, ToolTranscriptContext } from "./tools/ToolTranscriptContext";

// Optional Desktop quote integrations receive a compact reference, not a
// full transcript or a second copy of a potentially very large result.
function toolCitation(item: ToolItem): string {
  const input = toolCopyText({
    title: item.title,
    toolName: item.toolName,
    rawInput: item.rawInput,
  });
  const output = resultText(item.content);
  return `[Tool · ${item.toolName || item.toolKind} · ${item.status}]\n${input}${output ? `\n---\n${output.slice(0, 260)}${output.length > 260 ? "…" : ""}` : ""}`;
}

export function ToolDetailsBrowser({
  items,
  runs,
  selectedKey,
  desktop,
  provider,
  providerVersion,
  providerDigest,
  onSelect,
  onClose,
  onLocate,
  onQuoteToPrompt,
  historyComplete,
}: {
  items: RenderItem[];
  runs: ToolRun[];
  selectedKey: string | null;
  desktop: boolean;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  onSelect: (key: string) => void;
  onClose: () => void;
  onLocate: (key: string) => void;
  onQuoteToPrompt?: ((citation: string) => void) | undefined;
  historyComplete: boolean;
}): React.JSX.Element | null {
  const runIndex =
    selectedKey === null
      ? -1
      : runs.findIndex((candidate) => candidate.tools.some((tool) => tool.key === selectedKey));
  const run = runIndex >= 0 ? runs[runIndex] : undefined;
  const itemIndex = run?.tools.findIndex((tool) => tool.key === selectedKey) ?? -1;
  const item = itemIndex >= 0 ? run?.tools[itemIndex] : undefined;
  const [rawByKey, setRawByKey] = useState<Record<string, boolean>>({});
  const bodyRef = useRef<HTMLDivElement>(null);
  const currentRef = useRef<HTMLDivElement>(null);
  const anchorSpacerRef = useRef<HTMLDivElement>(null);
  const historyRef = useRef<HTMLElement>(null);
  const dialogRootRef = useRef<HTMLDivElement>(null);
  const scrollByKey = useRef(new Map<string, number>());
  const navigationChord = useRef<number | null>(null);
  const [navigationPrefixArmed, setNavigationPrefixArmed] = useState(false);
  const rawOnly = item
    ? toolUsesRawOnly({
        kind: item.toolKind,
        toolName: item.toolName,
        title: item.title,
        rawInput: item.rawInput,
      })
    : false;

  const { detailReadyKey, markDetailReady } = useToolDetailReveal({
    itemKey: item?.key,
    bodyRef,
    currentRef,
    anchorSpacerRef,
    scrollByKey,
  });

  useLayoutEffect(() => {
    if (!desktop || runIndex < 0) return;
    historyRef.current
      ?.querySelector<HTMLElement>(`[data-tool-run-index="${runIndex}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [desktop, runIndex]);

  const select = (next: ToolItem | undefined): void => {
    if (!next || !item) return;
    const scroller = scrollableAncestor(bodyRef.current);
    if (scroller) {
      scrollByKey.current.set(item.key, scroller.scrollTop);
      if (run?.tools.some((tool) => tool.key === next.key)) {
        // A continuous MCP run is one browser page. Selecting one of its rows
        // swaps the page's active call in place: retain the run list's viewport
        // and skip the delayed-detail skeleton. Only cross-run navigation gets
        // the normal focus/anchor alignment performed by the layout effect.
        scrollByKey.current.set(next.key, scroller.scrollTop);
        markDetailReady(next.key);
      }
    }
    onSelect(next.key);
  };

  const quote = useCallback(() => {
    if (!item || !onQuoteToPrompt) return;
    onQuoteToPrompt(toolCitation(item));
    onClose();
  }, [item, onQuoteToPrompt, onClose]);
  const quoteAction = onQuoteToPrompt ? quote : undefined;

  useToolDetailsKeyboard({
    desktop,
    item,
    runIndex,
    rawOnly,
    runs,
    dialogRootRef,
    navigationChord,
    setNavigationPrefixArmed,
    setRawByKey,
    select,
    onClose,
    onLocate,
    onQuote: quoteAction,
  });

  if (!item) return null;
  // A search query has no useful alternate presentation: formatting it only
  // duplicates the query while adding two layers of layout controls. Keep the
  // transport JSON as the single, inspectable representation so input and
  // output retain their exact shape across Codex, Claude and future ACPs.
  const raw = rawOnly || (rawByKey[item.key] ?? false);
  const firstRunItemIndex = items.findIndex((candidate) => candidate.key === run?.tools[0]?.key);
  const lastRunItemIndex = items.findIndex((candidate) => candidate.key === run?.tools.at(-1)?.key);
  const previousToolIndex =
    runIndex > 0
      ? items.findIndex((candidate) => candidate.key === runs[runIndex - 1]?.tools.at(-1)?.key)
      : -1;
  const nextToolIndex =
    runIndex < runs.length - 1
      ? items.findIndex((candidate) => candidate.key === runs[runIndex + 1]?.tools[0]?.key)
      : items.length;
  const before = items.slice(previousToolIndex + 1, firstRunItemIndex);
  const after = items.slice(lastRunItemIndex + 1, nextToolIndex);
  const running = item.status === "in_progress" || item.status === "pending";
  const ctx: ToolCtx = {
    provider,
    providerVersion,
    providerDigest,
    toolName: item.toolName,
    kind: item.toolKind,
    title: item.title,
    rawInput:
      item.rawInput && typeof item.rawInput === "object" && !Array.isArray(item.rawInput)
        ? (item.rawInput as Record<string, unknown>)
        : {},
    content: item.content,
    running,
    status: item.status,
  };
  const heading = toolHeading({
    provider,
    toolName: item.toolName,
    kind: item.toolKind,
    title: item.title,
    rawInput: item.rawInput,
  });
  const runTitle = run?.server
    ? run.server
        .split(/[-_]/u)
        .filter(Boolean)
        .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
        .join(" ")
    : null;

  const mobileNavigationItems = (
    <>
      <IconButton
        aria-label="Previous tool run"
        disabled={runIndex === 0}
        onClick={(): void => select(runs[runIndex - 1]?.tools.at(-1))}
        sx={{ width: 44, height: 44, justifySelf: "start" }}
      >
        <NavigateBefore />
      </IconButton>
      <Typography
        aria-label={`Tool run ${runIndex + 1} of ${runs.length}${historyComplete ? "" : " loaded"}`}
        variant="caption"
        sx={{
          px: 0.75,
          fontWeight: 700,
          color: "text.secondary",
          fontVariantNumeric: "tabular-nums",
        }}
      >
        {runIndex + 1} / {runs.length}
        {historyComplete ? "" : "+"}
      </Typography>
      <Tooltip title="Close details">
        <IconButton
          aria-label="Close tool details"
          onClick={onClose}
          sx={{ width: 44, height: 44, justifySelf: "center" }}
        >
          <Close />
        </IconButton>
      </Tooltip>
      <IconButton
        aria-label="Next tool run"
        disabled={runIndex >= runs.length - 1}
        onClick={(): void => select(runs[runIndex + 1]?.tools[0])}
        sx={{ width: 44, height: 44, justifySelf: "end" }}
      >
        <NavigateNext />
      </IconButton>
      <Tooltip title="Locate in transcript">
        <IconButton
          aria-label="Locate tool in transcript"
          onClick={(): void => onLocate(item.key)}
          sx={{ width: 44, height: 44 }}
        >
          <MyLocation fontSize="small" />
        </IconButton>
      </Tooltip>
    </>
  );

  const navigation = (
    <Box sx={{ width: "min(100%, 282px)", mx: "auto" }}>
      <FloatingActionIsland columns="44px minmax(58px, 1fr) 44px 44px 44px">
        {mobileNavigationItems}
      </FloatingActionIsland>
    </Box>
  );

  const details = (
    <Box
      ref={bodyRef}
      sx={{
        position: "relative",
        ...(desktop
          ? { minHeight: "100%", minWidth: 0, display: "flex", flexDirection: "column" }
          : { maxWidth: "none", mx: 0 }),
      }}
    >
      <Stack
        spacing={desktop ? 0 : 1.25}
        sx={desktop ? { flex: 1, minWidth: 0, gap: uiSize(8) } : undefined}
      >
        <ToolTranscriptContext
          key={`${item.key}-before`}
          items={before}
          position="before"
          defaultOpen={desktop}
        />
        <ToolDetailsRunCalls
          run={run}
          runTitle={runTitle}
          itemIndex={itemIndex}
          selectedKey={item.key}
          provider={provider}
          select={select}
        />
        {!desktop && (
          <Stack ref={currentRef} direction="row" spacing={1} alignItems="center">
            <Box sx={{ pt: 0.25, color: "text.secondary" }}>
              {toolIcon(run?.server ? "mcp" : item.toolKind)}
            </Box>
            <Typography
              sx={{
                flex: 1,
                minWidth: 0,
                overflowWrap: "anywhere",
                fontFamily: !run?.server
                  ? "ui-monospace, SFMono-Regular, Menlo, monospace"
                  : "var(--matrix-reading-font, var(--cowboy-reading-font, inherit))",
                fontSize: !run?.server ? "0.9em" : undefined,
              }}
            >
              {heading}
            </Typography>
            <ToolStatusChip status={item.status} />
          </Stack>
        )}
        <ToolDetailsFormatBody
          item={item}
          ctx={ctx}
          raw={raw}
          rawOnly={rawOnly}
          running={running}
          desktop={desktop}
          detailReady={detailReadyKey === item.key}
          currentRef={desktop ? currentRef : undefined}
          provider={provider}
          providerVersion={providerVersion}
          providerDigest={providerDigest}
          onToggleRaw={(isRaw) => setRawByKey((state) => ({ ...state, [item.key]: isRaw }))}
        />
        <ToolTranscriptContext
          key={`${item.key}-after`}
          items={after}
          position="after"
          phase={running ? "running" : runIndex < runs.length - 1 ? "ready" : "settled"}
          defaultOpen={desktop}
        />
        <Box ref={anchorSpacerRef} aria-hidden />
      </Stack>
    </Box>
  );

  const desktopHistory = (
    <ToolDetailsHistoryRail
      historyRef={historyRef}
      runs={runs}
      runIndex={runIndex}
      historyComplete={historyComplete}
      provider={provider}
      onSelect={select}
    />
  );

  return createPortal(
    desktop ? (
      <ToolDetailsDesktopDialog
        dialogRootRef={dialogRootRef}
        heading={heading}
        providerLabel={providerName(provider, providerVersion, providerDigest)}
        runIndex={runIndex}
        runsLength={runs.length}
        historyComplete={historyComplete}
        runTitle={runTitle}
        rawOnly={rawOnly}
        navigationPrefixArmed={navigationPrefixArmed}
        desktopHistory={desktopHistory}
        details={details}
        onPreviousRun={(): void => select(runs[runIndex - 1]?.tools.at(-1))}
        onNextRun={(): void => select(runs[runIndex + 1]?.tools[0])}
        onLocate={(): void => onLocate(item.key)}
        onQuoteToPrompt={quoteAction}
        onClose={onClose}
      />
    ) : (
      <Sheet
        open
        onClose={onClose}
        title="Tool details"
        hideMobileTitle
        wide
        forceSheet
        cover
        mobileDismiss="none"
        actions={navigation}
      >
        {details}
      </Sheet>
    ),
    document.body,
  );
}
