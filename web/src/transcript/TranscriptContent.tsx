import { ScheduleOutlined, Stop } from "@mui/icons-material";
import { Box, Button, ButtonBase, CircularProgress, Stack, Typography } from "@mui/material";
import { memo, useLayoutEffect, useMemo, useRef, type ComponentProps, type ReactNode } from "react";
import { useSessionSwitchFirstScreen } from "../app/useSessionSwitchMonitoring";
import { optimisticQuestionKey } from "../explore/optimisticPages";
import type { useBackgroundTasks, useStopStates } from "../useBackgroundTasks";
import type { RenderItem } from "../derive";
import { groupToolRuns } from "../deriveChunks";
import { sameToolRun, toolRunInputs, toolRunRows, type ToolRunInputs } from "./transcriptToolRun";
import { ToolGroupHeading } from "../tools/ToolGroupHeading";
import { importantHaptic } from "../haptic";
import { InlineAncestorTranscript } from "../InlineAncestorTranscript";
import { hasInheritedHistory } from "../successorHandoff";
import { useConversationEmptyMode } from "../useTranscriptAuxStore";
import { mobileTranscriptTailGap } from "../mobileComposerPrimitives";
import type { Status } from "../protocol";
import type { PendingTranscriptMessage } from "./pendingTranscriptMessage";
import { cancelTurn, retrySessionHydration } from "./useTranscriptStoreActions";
import { TRANSCRIPT_FIRST_LINE_GLYPH_SX, TRANSCRIPT_LEADING } from "./transcriptRowChrome";
import { useSurfaceProfile } from "../surface/SurfaceProfile";
import { Keycap, Text, UI_CHIP_LABEL, UI_ICON, UI_TYPOGRAPHY_VARIANTS, uiSize, useUiTokens } from "../ui";
import { desktopShortcutCaps } from "../desktop/commands/DesktopKeycap";
import { DESKTOP_SHORTCUTS } from "../desktop/commands/workspaceShortcuts";
import { TranscriptCachedCaption } from "../TranscriptCachedCaption";
import { CompactingWidget, ItemView, OptimisticUserBubble, ToolCard, ToolRunCard } from "../TranscriptItems";
import { sendImagePreviews, type SendImagePreviews } from "../sendImagePreviews";
import { transcriptRestoreCaption } from "../transcriptLoadingPresentation";
import { transcriptRowContainment } from "../transcriptMotion";
import {
  type ConversationEmptyContext,
  type ConversationEmptyKind,
  ConversationEmptyState,
  TranscriptLoadingFill,
} from "../TranscriptPlaceholders";
import { ScrollbackBoundary } from "./ScrollbackBoundary";
import { shouldShowScrollbackLoadingSkeleton } from "../transcriptViewport";
import type { TurnForkPoint } from "../turnForkPoints";
import { shouldShowQuietBadge } from "../turnWaiting";
import {
  isRunningTool,
  SCROLLBACK_IDLE_BOUNDARY_HEIGHT,
  ThinkingIndicator,
  toolLocateFlash,
} from "./TranscriptTailIndicators";

export interface TranscriptContentProps {
  sessionId: string;
  status: Status;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  desktopNavigation: boolean;
  managesScrollHistory: boolean;
  working: boolean;
  quietMin: number;
  waitingOnHuman: boolean;
  showTrailingDots: boolean;
  showLiveCompactionRequest: boolean;
  compacting: boolean;
  lastSig: string;
  runningCommand: string | undefined;
  crashDetail: string | null;
  conversationContext: ConversationEmptyContext;
  blockingTranscriptRestore: boolean;
  loading: boolean;
  items: RenderItem[];
  emptyPresentation: {
    kind: ConversationEmptyKind;
    preparing: boolean;
  } | null;
  pageFooter?: React.ReactNode;
  shortContentAtTop: boolean;
  optimisticMsgs: readonly PendingTranscriptMessage[];
  mountedItems: RenderItem[];
  streamingRowKey: string | null;
  previewLinksRowKey: string | null;
  locatedToolKey: string | null;
  selectedToolKey: string | null;
  openTool: (key: string) => void;
  background: ReturnType<typeof useBackgroundTasks>;
  taskStops: ReturnType<typeof useStopStates>;
  forkEligible?: boolean | undefined;
  desktopForkPoints: ReadonlyMap<string, TurnForkPoint> | undefined;
  recycledHeight: number;
  paging:
    | {
        beforeSeq: number | null;
        reachedStart: boolean;
      }
    | undefined;
  backfillingViewport: boolean;
  scrollbackFailed: boolean;
  scrollbackLoading: boolean;
  scrollbackFillHeight: number;
  showHistoryLoadingFill: boolean;
  viewportBackfillPaused: boolean;
  onRetryScrollback: () => void;
  onContinueViewportBackfill: () => void;
}

function StalledTurnInterrupt({
  sessionId,
  quietMin,
}: Pick<TranscriptContentProps, "sessionId" | "quietMin">): React.JSX.Element {
  const tokens = useUiTokens();
  const desktop = useSurfaceProfile().kind === "desktop";
  return (
    <Box sx={{ py: 0.625, display: "flex", justifyContent: "flex-start" }}>
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: `${TRANSCRIPT_LEADING.size} minmax(0, 1fr) auto`,
          alignItems: "start",
          alignContent: "center",
          ...UI_TYPOGRAPHY_VARIANTS.caption,
          minWidth: 0,
          gap: TRANSCRIPT_LEADING.gap,
          px: TRANSCRIPT_LEADING.cardInset,
          py: uiSize(4),
          borderRadius: uiSize(5),
          bgcolor: tokens.surface.subtle,
          border: `${TRANSCRIPT_LEADING.perimeter} solid ${tokens.border.subtle}`,
        }}
      >
        <Box component="span" data-transcript-leading-glyph sx={{ ...TRANSCRIPT_FIRST_LINE_GLYPH_SX, color: tokens.tones.warning.fg }}>
          <ScheduleOutlined />
        </Box>
        <Text role="caption" tone="secondary">
          已等待 {quietMin} 分钟无响应
        </Text>
        <ButtonBase
          onClick={(): void => {
            importantHaptic();
            cancelTurn(sessionId);
          }}
          sx={{
            bgcolor: tokens.tones.error.bg,
            color: tokens.tones.error.fg,
            border: `1px solid ${tokens.tones.error.border}`,
            borderRadius: uiSize(5),
            ...(desktop ? { height: uiSize(24), px: uiSize(7) } : { minHeight: 32, px: 1.25 }),
            gap: uiSize(4),
            alignSelf: "center",
            ...UI_CHIP_LABEL,
            "&:hover": {
              bgcolor: `color-mix(in oklch, ${tokens.tones.error.fg} 12%, ${tokens.tones.error.bg})`,
            },
            "&.Mui-focusVisible": { outline: `2px solid ${tokens.border.focus}` },
          }}
        >
          <Stop sx={{ fontSize: UI_ICON.xs }} />
          中断
          {desktop && (
            <Keycap keys={desktopShortcutCaps(DESKTOP_SHORTCUTS.stop).join(" ")} size="xs" />
          )}
        </ButtonBase>
      </Box>
    </Box>
  );
}

function TranscriptTailSection(props: TranscriptContentProps): React.JSX.Element {
  const {
    sessionId,
    provider,
    providerVersion,
    providerDigest,
    desktopNavigation,
    working,
    quietMin,
    waitingOnHuman,
    showTrailingDots,
    showLiveCompactionRequest,
    lastSig,
    runningCommand,
    pageFooter,
    shortContentAtTop,
    loading,
    items,
    optimisticMsgs,
  } = props;
  return (
    <>
      {/* column-reverse makes the first DOM child visually lowest.
                  Keep the page-turn footer next to the persistent Page Dock;
                  the flexible remainder belongs between short content and its
                  footer, never below the footer as a large dead zone. */}
      <Box
        aria-hidden
        data-transcript-tail-clearance
        sx={{
          height: `${mobileTranscriptTailGap}px`,
          flex: `0 0 ${mobileTranscriptTailGap}px !important`,
          pointerEvents: "none",
        }}
      />
      <TranscriptCachedCaption sessionId={sessionId} />
      {pageFooter}
      {shortContentAtTop && (
        <Box
          aria-hidden
          data-transcript-page-spacer
          sx={{
            flex: "1 1 0 !important",
            minHeight: 0,
            pointerEvents: "none",
            userSelect: "none",
            WebkitUserSelect: "none",
          }}
        />
      )}

      {/* Still-waiting row: after QUIET_BADGE_MIN of no turn activity
                (timeline growth or live terminal output) on a working turn,
                surface the silence + a REAL red Stop button. A silent pending
                tool is still quiet; an unanswered permission is a human wait. */}
      {shouldShowQuietBadge(working, quietMin, waitingOnHuman) && (
        <StalledTurnInterrupt sessionId={sessionId} quietMin={quietMin} />
      )}
      {showTrailingDots && (
        <Box
          data-transcript-tail-row="activity"
          sx={{ pt: 1.5, pb: 0.625, display: "flex", flexDirection: "column" }}
        >
          <ThinkingIndicator
            provider={provider}
            providerVersion={providerVersion}
            providerDigest={providerDigest}
            activityKey={lastSig}
            sessionId={sessionId}
            runningCommand={runningCommand}
          />
        </Box>
      )}
      {showLiveCompactionRequest && (
        <Box sx={{ py: 0.625, display: "flex", flexDirection: "column" }}>
          <CompactingWidget
            active
            provider={provider}
            providerVersion={providerVersion}
            providerDigest={providerDigest}
            desktop={desktopNavigation}
          />
        </Box>
      )}
      {/* Optimistic chat bubbles: newest-first in the DOM (column-reverse →
                they sit just above the latest real item / below the dots). */}
      {optimisticMsgs
        .slice()
        .reverse()
        .map((om) => (
          <Box
            key={optimisticQuestionKey(om)}
            data-key={optimisticQuestionKey(om)}
            sx={{ py: 0.625, display: "flex", flexDirection: "column" }}
          >
            <OptimisticUserBubble sessionId={sessionId} message={om} />
          </Box>
        ))}
      {loading && items.length === 0 && optimisticMsgs.length > 0 && !hasInheritedHistory(sessionId) && (
        <Stack
          data-transcript-background-restore
          role="status"
          aria-live="polite"
          direction="row"
          alignItems="flex-start"
          sx={{ py: 0.625, px: TRANSCRIPT_LEADING.inset, typography: "caption", gap: TRANSCRIPT_LEADING.gap, color: "text.secondary" }}
        >
          <Box component="span" data-transcript-leading-glyph sx={TRANSCRIPT_FIRST_LINE_GLYPH_SX}>
            <CircularProgress size={TRANSCRIPT_LEADING.size} thickness={4} color="inherit" />
          </Box>
          <Typography variant="caption">Restoring earlier conversation…</Typography>
          <Button
            size="small"
            variant="text"
            onClick={() => void retrySessionHydration(sessionId)}
            sx={{ minHeight: 30, textTransform: "none", alignSelf: "center" }}
          >
            Retry
          </Button>
        </Stack>
      )}
    </>
  );
}

// Growing the detached history in batches should only render the rows those
// batches add. In particular, keep the existing row wrappers' styles stable.
const rowStyles = new Map<string, ReturnType<typeof makeRowSx>>();
function makeRowSx(contain: string, located: boolean, grouped: boolean) {
  return { py: grouped ? 0 : 0.625, display: "flex", flexDirection: "column" as const, contain,
    color: located ? "primary.main" : undefined,
    animation: located ? `${toolLocateFlash} 1.4s ease-out` : undefined,
    borderRadius: located ? 1 : undefined };
}
function rowSx({ contain }: { contain: string }, located: boolean, grouped: boolean) {
  const key = `${contain}:${located}:${grouped}`;
  let style = rowStyles.get(key);
  if (!style) { style = makeRowSx(contain, located, grouped); rowStyles.set(key, style); }
  return style;
}

function TranscriptRowFrame({
  item, streaming, desktop, located, grouped, children,
}: {
  item: RenderItem;
  streaming: boolean | undefined;
  desktop: boolean;
  located: boolean;
  grouped: boolean;
  children: ReactNode;
}): React.JSX.Element {
  return (
    <Box
      data-key={item.key}
      data-streaming-row={streaming ? "true" : undefined}
      {...(desktop ? { "data-desktop-item": item.key, tabIndex: -1 } : {})}
      sx={rowSx({ contain: transcriptRowContainment(
        Boolean(streaming) || isRunningTool(item),
        item.kind === "message" && item.chunks.some((chunk) => chunk.type === "image"),
        desktop,
      ) }, located, grouped)}
    >
      {item.kind === "message" && item.partialStart && (
        <Typography variant="caption" color="text.secondary">Answer continues from above</Typography>
      )}
      {children}
    </Box>
  );
}

const TranscriptRow = memo(function TranscriptRow({
  located,
  ...view
}: ComponentProps<typeof ItemView> & { located: boolean }): React.JSX.Element {
  return (
    <TranscriptRowFrame item={view.item} streaming={view.streaming} desktop={view.desktop}
      located={located} grouped={!!view.groupedTool}>
      <ItemView {...view} />
    </TranscriptRowFrame>
  );
});

const TranscriptToolRow = memo(function TranscriptToolRow({
  item, desktop, selected, located, streaming, onOpen, sameToolGroup, groupCount, groupOutcome, groupTone, groupEnd,
}: ComponentProps<typeof ToolCard> & { located: boolean; streaming: boolean }): React.JSX.Element {
  return (
    <TranscriptRowFrame item={item} streaming={streaming} desktop={desktop} located={located} grouped>
      {/* On Desktop the heading shares the first row's text lane to preserve
          T9 density. Mobile gives it a compact line of its own so it cannot
          displace that child's useful arguments. The row frame owns its
          height for recycling and keeps the heading out of keyboard order. */}
      {!desktop && groupCount !== undefined && <ToolGroupHeading item={item} groupCount={groupCount} groupOutcome={groupOutcome} groupTone={groupTone} mobile />}
      <ToolCard item={item} desktop={desktop} selected={selected} onOpen={onOpen} grouped
        sameToolGroup={sameToolGroup ?? false} groupCount={desktop ? groupCount : undefined}
        groupOutcome={desktop ? groupOutcome : undefined} groupTone={desktop ? groupTone : undefined}
        groupEnd={groupEnd} />
    </TranscriptRowFrame>
  );
});

// The run owns its children: remapping JSX outside this memo would make
// every completed wrapper render again even when all its rows can bail out.
export const TranscriptToolRun = memo(function TranscriptToolRun({
  group, desktop, selectedToolKey, locatedToolKey, streamingRowKey, openTool,
}: ToolRunInputs): React.JSX.Element {
  return (
    <ToolRunCard>
      {toolRunRows(group).reverse().map(({ item, ...groupProps }) => (
        <TranscriptToolRow key={item.key} item={item} desktop={desktop} {...groupProps}
          selected={item.key === selectedToolKey} located={item.key === locatedToolKey}
          streaming={item.key === streamingRowKey} onOpen={openTool} />
      ))}
    </ToolRunCard>
  );
}, sameToolRun);

export const TranscriptRowsList = memo(function TranscriptRowsList({
  sessionId,
  status,
  provider,
  providerVersion,
  providerDigest,
  desktopNavigation,
  mountedItems,
  streamingRowKey,
  previewLinksRowKey,
  locatedToolKey,
  selectedToolKey,
  openTool,
  background,
  taskStops,
  desktopForkPoints,
  forkEligible,
  previousSendPreviews,
}: Pick<TranscriptContentProps, "sessionId" | "status" | "provider" | "providerVersion" | "providerDigest" | "desktopNavigation" | "mountedItems" | "streamingRowKey" | "previewLinksRowKey" | "locatedToolKey" | "selectedToolKey" | "openTool" | "background" | "taskStops" | "desktopForkPoints" | "forkEligible"> & {
  previousSendPreviews?: ReadonlyMap<string, SendImagePreviews> | undefined;
}): React.JSX.Element {
  const groups = useMemo(() => groupToolRuns(mountedItems).reverse(), [mountedItems]);
  const renderRow = (item: RenderItem, grouped: boolean) => (
    <TranscriptRow
      key={item.key}
      item={item}
      groupedTool={grouped}
      streaming={item.key === streamingRowKey}
      previewLinks={item.key === previewLinksRowKey}
      located={locatedToolKey === item.key}
      sessionId={sessionId}
      status={status}
      provider={provider}
      providerVersion={providerVersion}
      providerDigest={providerDigest}
      desktop={desktopNavigation}
      selectedToolKey={null}
      onOpenTool={openTool}
      tasks={item.kind === "subagent" || item.kind === "call" ? background : undefined}
      stops={item.kind === "subagent" || item.kind === "call" ? taskStops : undefined}
      forkEligible={forkEligible}
      forkPoint={desktopForkPoints?.get(item.key)}
      imagePreviews={item.kind === "message" && item.role === "user" && item.cmid !== undefined ? previousSendPreviews?.get(item.cmid) : undefined}
    />
  );
  // Keep the same newest-first DOM order, both between runs and within a run.
  // This preserves per-row keys and the reader/scrollback anchoring contract.
  return <>
    {groups.map((group) => group[0]!.kind === "tool"
      ? <TranscriptToolRun key={group[0]!.key} {...toolRunInputs(group, desktopNavigation, openTool, selectedToolKey, locatedToolKey, streamingRowKey)} />
      : renderRow(group[0]!, false))}
  </>;

});

function TranscriptRowsSection(props: TranscriptContentProps): React.JSX.Element {
  const {
    sessionId,
    status,
    provider,
    providerVersion,
    providerDigest,
    desktopNavigation,
    mountedItems,
    streamingRowKey,
    previewLinksRowKey,
    locatedToolKey,
    selectedToolKey,
    openTool,
    background,
    taskStops,
    desktopForkPoints,
    forkEligible,
    recycledHeight,
    optimisticMsgs,
  } = props;
  const previews = useMemo(() => sendImagePreviews(optimisticMsgs), [optimisticMsgs]);
  const committed = useRef<{ sessionId: string; previews: Map<string, SendImagePreviews> } | undefined>(undefined);
  const previousSendPreviews = committed.current?.sessionId === sessionId && committed.current.previews !== previews
    ? committed.current.previews
    : undefined;
  // The first confirmed render borrows the previously presented pixels. Once
  // that render commits, only mounted image views keep their individual leases.
  useLayoutEffect(() => {
    if (committed.current?.previews !== previews) committed.current?.previews.clear();
    committed.current = { sessionId, previews };
  }, [sessionId, previews]);
  return (
    <>
      <TranscriptRowsList sessionId={sessionId} status={status} provider={provider} providerVersion={providerVersion} providerDigest={providerDigest} desktopNavigation={desktopNavigation} mountedItems={mountedItems} streamingRowKey={streamingRowKey} previewLinksRowKey={previewLinksRowKey} locatedToolKey={locatedToolKey} selectedToolKey={selectedToolKey} openTool={openTool} background={background} taskStops={taskStops} desktopForkPoints={desktopForkPoints} forkEligible={forkEligible} previousSendPreviews={previousSendPreviews} />
      {recycledHeight > 0 && (
        <Box
          aria-hidden
          data-transcript-recycled-spacer
          style={{ height: recycledHeight, flex: "0 0 auto", pointerEvents: "none" }}
        />
      )}
    </>
  );
}

/** Everything above the conversation's first row. */
function TranscriptHistoryBoundary(props: TranscriptContentProps): React.JSX.Element {
  const {
    sessionId,
    desktopNavigation,
    managesScrollHistory,
    paging,
    backfillingViewport,
    scrollbackFailed,
    scrollbackLoading,
    scrollbackFillHeight,
    showHistoryLoadingFill,
    viewportBackfillPaused,
    onRetryScrollback,
    onContinueViewportBackfill,
  } = props;
  return (
    <>
      <ScrollbackBoundary
        key={sessionId}
        visible={paging != null && shouldShowScrollbackLoadingSkeleton({
          managed: managesScrollHistory,
          desktop: desktopNavigation,
          backfillingViewport,
          beforeSeq: paging.beforeSeq,
          reachedStart: paging.reachedStart,
        })}
        reachedStart={paging?.reachedStart === true}
        height={scrollbackFailed ? 44 : scrollbackLoading ? scrollbackFillHeight : SCROLLBACK_IDLE_BOUNDARY_HEIGHT}
        loading={scrollbackLoading}
        failed={scrollbackFailed}
        onRetry={onRetryScrollback}
      />
      {!desktopNavigation && showHistoryLoadingFill && (
        <TranscriptLoadingFill
          readable={props.mountedItems.length > 0 || props.optimisticMsgs.length > 0}
          label={transcriptRestoreCaption(viewportBackfillPaused ? "paused" : "backfill")}
          paused={viewportBackfillPaused}
          onContinue={viewportBackfillPaused ? onContinueViewportBackfill : undefined}
        />
      )}
    </>
  );
}

export function TranscriptContent(props: TranscriptContentProps): React.JSX.Element {
  useSessionSwitchFirstScreen(
    props.sessionId,
    !props.blockingTranscriptRestore && props.mountedItems.length > 0,
  );
  const {
    sessionId,
    status,
    desktopNavigation,
    crashDetail,
    conversationContext,
    blockingTranscriptRestore,
    emptyPresentation,
    recycledHeight,
    paging,
  } = props;
  const kind = emptyPresentation?.kind;
  const inLineage = useConversationEmptyMode(sessionId, kind ?? "ready") === "lineage";
  const restoring = blockingTranscriptRestore && kind !== "preparing" && kind !== "blocked";
  const conversation = !restoring && emptyPresentation === null;
  // The conversation's true first row: where it came from. A successor passes
  // through restoring, preparing and its first message within a second, so
  // this keeps one position across all of them and its rows never remount.
  const inherited = inLineage && kind !== "cleared" && (
    restoring
      ? hasInheritedHistory(sessionId)
      : conversation
        ? recycledHeight === 0 && (paging?.reachedStart ?? true)
        : true
  );
  return (
    <>
      {conversation
        ? <TranscriptTailSection {...props} />
        : !restoring && emptyPresentation !== null && (
          <ConversationEmptyState
            sessionId={sessionId}
            kind={emptyPresentation.kind}
            preparing={emptyPresentation.preparing}
            sleeping={status === "exited"}
            crashDetail={crashDetail}
            context={conversationContext}
            desktop={desktopNavigation}
          />
        )}
      {conversation && <TranscriptRowsSection {...props} />}
      {inherited && <InlineAncestorTranscript sessionId={sessionId} desktop={desktopNavigation} />}
      {conversation && <TranscriptHistoryBoundary {...props} />}
    </>
  );
}
