import { PiUsage } from "./service/PiUsage";
import { TranscriptBackgroundLine } from "./BackgroundTasksBar";
// Paged transcript. One row per canonical `RenderItem`; every row remains in
// normal layout so native scroll anchoring can track streamed markdown / code
// blocks / images as they grow.
//
// A JavaScript virtualizer was deliberately removed: unmounting variable-height
// rows breaks the iOS column-reverse anchor and loses local tool/permission-card
// state. Server history paging and live event coalescing bound the expensive
// work without fighting native momentum scrolling.

import { Box } from "@mui/material";
import type React from "react";
import { useLayoutEffect, useMemo } from "react";
import { noteStallCommit } from "./stallContext";
import { useForkEligible } from "./useTranscriptAuxStore";
import { BackgroundTasksInspector } from "./BackgroundTasksInspector";
import { conversationClearEnterMs, conversationClearExitMs } from "./conversationClearance";
import { desktopScrollbarSx } from "./desktop/desktopScrollbar";
import type { Envelope, Status } from "./protocol";
import { readerTopEdge, readerTopInset } from "./readerTopEdge";
import { useReadingSettings } from "./readingSettings";
import { StatusOverReader } from "./desktop/reader/ApprovalOverReader";
import { SessionStatusBar } from "./SessionStatusBar";
import { glyphSize } from "./surface/desktopSize";
import { ExploreOpenToolBridge } from "./tasks/MobileSessionActivityButton";
import { ToolDetailsBrowser } from "./ToolDetailsBrowser";
import { transcriptFrameIsolationSx, transcriptScrollerChildSx } from "./transcriptMotion";
import {
  type ConversationEmptyContext,
  fallbackConversationContext,
  TranscriptViewportRestoreMask,
  TranscriptSkeleton,
} from "./TranscriptPlaceholders";
import { shouldShowBlockingTranscriptRestore } from "./transcriptRestorePolicy";
import {
  conversationEmptyPresentation,
  shouldShowClearedConversationEmptyState,
  shouldShowFreshSessionEmptyState,
} from "./transcriptViewport";
import { useInitialTranscriptSkeleton } from "./transcript/useInitialTranscriptSkeleton";
import { retrySessionHydration } from "./transcript/useTranscriptStoreActions";
import { TranscriptContent } from "./transcript/TranscriptContent";
import { TranscriptScaleContext, useTranscriptScaleContext } from "./transcript/TranscriptMarkdown";
import { DelegationWaitLine } from "./transcript/DelegationWaitLine";
import { VIEWPORT_BACKFILL_PAGE_LIMIT } from "./transcript/TranscriptTailIndicators";
import {
  type DesktopMessageJumpRequest,
  useTranscriptScrollListeners,
} from "./transcript/transcriptScrollListeners";
import {
  useTranscriptDetachedAndNonceEffects,
  useTranscriptLiveFollowEffects,
  useTranscriptLocateAndReveal,
  useTranscriptViewportRestore,
} from "./transcript/useTranscriptAnchorEffects";
import { hasInheritedHistory } from "./successorHandoff";
import { useTranscriptHistoryPaging } from "./transcript/useTranscriptHistoryPaging";
import { useTranscriptPresentation } from "./transcript/useTranscriptPresentation";
import { useTranscriptSharedRefs } from "./transcript/useTranscriptSharedRefs";

import { heldBack } from "./service/accountHold";
import { useSessionMeta } from "./service/sessionOffers";
import { UI_FONT_FAMILY, UI_TYPE } from "./ui/tokens/designTokens";

export { ToolCard } from "./TranscriptItems";
export { ToolDetailsBrowser } from "./ToolDetailsBrowser";

const DESKTOP_READER_SX = {
  ...desktopScrollbarSx,
  fontFamily: UI_FONT_FAMILY.ui,
  fontSize: UI_TYPE.base,
  // The body exists even while the reply is streaming or the send is optimistic;
  // copy-action eligibility must never change the reading typography.
  "& [data-transcript-message-body], & [data-message-copy-id]": {
    fontFamily: UI_FONT_FAMILY.reading,
    fontSize: UI_TYPE.lg,
    lineHeight: 1.6,
  },
  "& h1, & h2, & h3, & h4, & h5, & h6, & button": { fontFamily: UI_FONT_FAMILY.ui },
  "& code, & pre": { fontFamily: UI_FONT_FAMILY.mono },
} as const;

const MOBILE_READER_SX = { fontSize: glyphSize(16) } as const;

export interface TranscriptProps {
  sessionId: string;
  timeline: Envelope[];
  status: Status;
  provider: string;
  providerVersion?: string | undefined;
  providerDigest?: string | undefined;
  cwd: string;
  emptyContext?: ConversationEmptyContext | undefined;
  loading: boolean;
  connected: boolean;
  topInset?: string | undefined;
  bottomInset?: string | undefined;
  onScrollableChange?: ((scrollable: boolean) => void) | undefined;
  desktopNavigation?: boolean;
  seedHistoryWindow?: boolean;
  historyPaging?: "scroll" | "page";
  visibleItemKeys?: ReadonlySet<string> | undefined;
  liveTail?: boolean | undefined;
  shortContentAtTop?: boolean | undefined;
  pageFooter?: React.ReactNode;
  pageId?: string | undefined;
  restoreAnchorKey?: string | null | undefined;
  onAnchorRestored?: (() => void) | undefined;
  statusBar?: boolean;
  /** Desktop pane chrome belongs to the bounded reader, above the status footer. */
  viewportOverlay?: React.ReactNode;
  desktopMessageJump?: DesktopMessageJumpRequest | undefined;
  magneticHaptics?: boolean;
  suppressTasksInspector?: boolean;
}

function transcriptReaderSx({
  clearPhase, desktopNavigation, padding, topInset, bottomInset, lineHeight,
}: {
  clearPhase: "idle" | "exit" | "enter";
  desktopNavigation: boolean;
  padding: number;
  topInset: string | undefined;
  bottomInset: string | undefined;
  lineHeight: number;
}) {
  return {
    flex: 1,
    minHeight: 0,
    overflowY: "auto",
    overflowX: "hidden",
    opacity: clearPhase === "exit" ? 0 : 1,
    transform: clearPhase === "exit" ? "translate3d(0, -10px, 0) scale(0.992)" : "none",
    transformOrigin: "center top",
    transition:
      clearPhase === "idle"
        ? "none"
        : `opacity ${clearPhase === "exit" ? conversationClearExitMs : conversationClearEnterMs}ms cubic-bezier(0.22, 1, 0.36, 1), transform ${clearPhase === "exit" ? conversationClearExitMs : conversationClearEnterMs}ms cubic-bezier(0.22, 1, 0.36, 1)`,
    "@media (prefers-reduced-motion: reduce)": {
      opacity: 1,
      transform: "none",
      transition: "none",
    },
    touchAction: "pan-y pinch-zoom",
    "& pre, & [data-markdown-table-scroll], & .katex-display": {
      touchAction: "pan-x pan-y pinch-zoom",
    },
    WebkitOverflowScrolling: "touch",
    display: "flex",
    flexDirection: "column-reverse",
    px: `${padding}px`,
    pt: `calc(${readerTopInset(topInset)} + 20px)`,
    scrollPaddingTop: `calc(${readerTopInset(topInset)} + 20px)`,
    pb: bottomInset ?? "12px",
    scrollPaddingBottom: bottomInset ?? "12px",
    lineHeight,
    fontFamily: "var(--matrix-reading-font, var(--cowboy-reading-font, inherit))",
    outline: "none",
    overscrollBehavior: "contain",
    overflowAnchor: "none",
    ...(desktopNavigation ? DESKTOP_READER_SX : MOBILE_READER_SX),
    "& > *": transcriptScrollerChildSx(desktopNavigation),
    "& > [data-transcript-loading-fill]": {
      flex: "1 1 0",
      minHeight: 0,
    },
  } as const;
}

/** Keep the Mobile frame exactly as before. Only a Desktop dock needs a
 * separate positioned viewport: its bottom boundary is the status footer's
 * top, not the bottom of the entire transcript frame. */
function TranscriptFrame({
  desktopNavigation,
  topInset,
  viewportOverlay,
  footer,
  children,
}: {
  desktopNavigation: boolean;
  topInset?: string | undefined;
  viewportOverlay?: React.ReactNode;
  footer: React.ReactNode;
  children: React.ReactNode;
}) {
  const frame = (
    <Box
      sx={(theme) => ({
        flex: 1,
        position: "relative",
        overflow: "hidden",
        ...transcriptFrameIsolationSx(desktopNavigation),
        ...readerTopEdge(theme, topInset),
        display: "flex",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
      })}
    >
      {desktopNavigation && viewportOverlay ? (
        <Box
          data-desktop-transcript-viewport=""
          sx={{
            position: "relative",
            display: "flex",
            flexDirection: "column",
            flex: 1,
            minHeight: 0,
            minWidth: 0,
            overflow: "hidden",
          }}
        >
          {children}
          {viewportOverlay}
        </Box>
      ) : children}
      {desktopNavigation && viewportOverlay ? <StatusOverReader>{footer}</StatusOverReader> : footer}
    </Box>
  );
  return frame;
}

// Callers key the Transcript by session/page to scope scroll ownership.
export function Transcript({
  sessionId,
  timeline,
  status,
  provider,
  providerVersion,
  providerDigest,
  cwd,
  emptyContext,
  loading,
  connected,
  topInset,
  bottomInset,
  onScrollableChange,
  desktopNavigation = false,
  historyPaging = "scroll",
  seedHistoryWindow = false,
  visibleItemKeys,
  liveTail = true,
  shortContentAtTop = false,
  pageFooter,
  pageId,
  restoreAnchorKey,
  onAnchorRestored,
  statusBar = true,
  viewportOverlay,
  desktopMessageJump,
  magneticHaptics = true,
  suppressTasksInspector = false,
}: TranscriptProps): React.JSX.Element {
  const managesScrollHistory = historyPaging === "scroll";
  const refs = useTranscriptSharedRefs({
    sessionId,
    pageId,
    timeline,
    managesScrollHistory,
    seedHistoryWindow: seedHistoryWindow && desktopNavigation && managesScrollHistory,
    magneticHaptics,
    restoreAnchorKey,
    onScrollableChange,
  });
  const pres = useTranscriptPresentation({
    sessionId,
    timeline,
    status,
    connected,
    desktopNavigation,
    managesScrollHistory,
    visibleItemKeys,
    liveTail,
    refs,
  });
  useLayoutEffect(() => { noteStallCommit(pres.mountedItems.length); });
  const { clearPhase, optimisticMsgs } = pres;
  const { padding, lineHeight } = useReadingSettings();
  const scaleContext = useTranscriptScaleContext(refs.parentRef, desktopNavigation);
  const hist = useTranscriptHistoryPaging({
    sessionId,
    pageId,
    managesScrollHistory,
    desktopNavigation,
    items: pres.items,
    mountedRowKeys: pres.mountedRowKeys,
    timeline,
    refs,
  });
  const { locateTask, locateTool } = useTranscriptLocateAndReveal({
    sessionId,
    desktopNavigation,
    managesScrollHistory,
    items: pres.paintedItems,
    timelineLength: timeline.length,
    selectedToolKey: pres.selectedToolKey,
    setSelectedToolKey: pres.setSelectedToolKey,
    setLocatedToolKey: pres.setLocatedToolKey,
    locateTimerRef: pres.locateTimerRef,
    pagingRef: hist.pagingRef,
    refs,
  });
  useTranscriptScrollListeners(
    desktopNavigation,
    refs,
    desktopMessageJump && pres.items.some((item) => item.key === desktopMessageJump.key)
      ? desktopMessageJump
      : undefined,
  );
  useTranscriptViewportRestore({
    sessionId,
    pageId,
    managesScrollHistory,
    desktopNavigation,
    items: pres.items,
    loading,
    // The cursor marks the contiguous tail; retained plan/permission events
    // may precede it without the intervening history being loaded.
    oldestLoadedSeq: hist.paging?.beforeSeq ?? timeline[0]?.seq ?? null,
    backfillingViewport: hist.backfillingViewport,
    restoreAnchorKey,
    onAnchorRestored,
    scrollbackFillRunRef: hist.scrollbackFillRunRef,
    scrollbackFillActiveRef: hist.scrollbackFillActiveRef,
    setScrollbackLoading: hist.setScrollbackLoading,
    refs,
  });
  useTranscriptLiveFollowEffects({
    sessionId,
    pageId,
    managesScrollHistory,
    working: pres.working,
    items: pres.items,
    optimisticMsgs: optimisticMsgs,
    refs,
  });
  useTranscriptDetachedAndNonceEffects({
    sessionId,
    managesScrollHistory,
    desktopNavigation,
    itemsLength: pres.items.length,
    presentedTimeline: pres.presentedTimeline,
    windowLive: pres.windowLive,
    refs,
  });

  const busy = status === "busy";
  const again = heldBack(useSessionMeta(sessionId));
  const showFreshSessionEmptyState = shouldShowFreshSessionEmptyState({
    loading,
    itemCount: hist.visibleItemCount,
    isLive: pres.isLive || status === "exited",
    busy,
    reachedStart: hist.paging?.reachedStart,
    timelineEventCount: timeline.length,
  });
  const sessionForkEligible = useForkEligible(sessionId);
  const clearedKinds = useMemo(() => shouldShowClearedConversationEmptyState(pres.items.map((item) => item.kind)), [pres.items]);
  const showClearedEmptyState = (pres.isLive || status === "exited") && !loading && clearedKinds;
  const conversationContext =
    emptyContext ?? fallbackConversationContext({ provider, providerVersion, providerDigest, cwd });
  const blockingTranscriptRestore = shouldShowBlockingTranscriptRestore(
    loading,
    hist.visibleItemCount,
    pres.pendingMessages.length,
  );
  const emptyPresentation = conversationEmptyPresentation({
    status,
    itemCount: hist.visibleItemCount,
    optimisticCount: optimisticMsgs.length,
    cleared: showClearedEmptyState,
    fresh: showFreshSessionEmptyState,
    unstarted:
      !loading &&
      (hist.paging?.reachedStart ?? true) &&
      pres.allItems.every((item) => item.kind === "lifecycle" || item.kind === "forked"),
  });
  const initialSkeleton = useInitialTranscriptSkeleton(
    sessionId,
    blockingTranscriptRestore && emptyPresentation?.kind !== "preparing" && emptyPresentation?.kind !== "blocked" &&
      !hasInheritedHistory(sessionId),
  );
  return (
    <TranscriptFrame
      desktopNavigation={desktopNavigation}
      topInset={topInset}
      viewportOverlay={viewportOverlay}
      footer={
        statusBar &&
        emptyPresentation?.kind !== "blocked" &&
        (again || status !== "exited" || (optimisticMsgs.length === 0 && emptyPresentation === null)) && (
          <SessionStatusBar
            sessionId={sessionId}
            status={status}
            desktop={desktopNavigation && viewportOverlay !== undefined}
            crashDetail={pres.crashDetail}
            crashKey={pres.crash?.key ?? null}
          />
        )
      }
    >
      <Box sx={{ position: "relative", display: "flex", flexDirection: "column", flex: 1, minHeight: 0, minWidth: 0 }}>
        <Box
          ref={refs.parentRef}
          data-transcript-session={sessionId}
          data-conversation-clear-phase={clearPhase === "idle" ? undefined : clearPhase}
          data-mobile-overflow-layer="true"
          data-render-paused={refs.renderPausedForScroll ? "true" : undefined}
          data-desktop-transcript-scroller={desktopNavigation ? "true" : undefined}
          data-ui-context-dock-boundary={desktopNavigation ? "" : undefined}
          tabIndex={0}
          sx={transcriptReaderSx({ clearPhase, desktopNavigation, padding, topInset, bottomInset, lineHeight })}
        >
          <TranscriptBackgroundLine sessionId={sessionId} desktop={desktopNavigation} tasks={pres.background.tasks} />
          <DelegationWaitLine sessionId={sessionId} />
          {liveTail && <PiUsage sessionId={sessionId} provider={provider} timeline={timeline} />}
          <TranscriptScaleContext.Provider value={scaleContext}>
            <TranscriptContent
              forkEligible={sessionForkEligible}
              sessionId={sessionId}
              status={status}
              provider={provider}
              providerVersion={providerVersion}
              providerDigest={providerDigest}
              desktopNavigation={desktopNavigation}
              managesScrollHistory={managesScrollHistory}
              working={pres.working}
              quietMin={pres.quietMin}
              waitingOnHuman={pres.waitingOnHuman}
              showTrailingDots={pres.showTrailingDots}
              showLiveCompactionRequest={pres.showLiveCompactionRequest}
              compacting={pres.compacting}
              lastSig={pres.lastSig}
              crashDetail={pres.crashDetail}
              conversationContext={conversationContext}
              loading={loading}
              items={pres.items}
              blockingTranscriptRestore={blockingTranscriptRestore}
              emptyPresentation={emptyPresentation}
              pageFooter={pageFooter}
              shortContentAtTop={shortContentAtTop}
              optimisticMsgs={optimisticMsgs}
              mountedItems={pres.mountedItems}
              streamingRowKey={pres.streamingRowKey}
              previewLinksRowKey={pres.previewLinksRowKey}
              locatedToolKey={pres.locatedToolKey}
              selectedToolKey={pres.selectedToolKey}
              openTool={pres.openTool}
              background={pres.background}
              taskStops={pres.taskStops}
              desktopForkPoints={pres.desktopForkPoints}
              recycledHeight={pres.recycledHeight}
              paging={hist.paging}
              backfillingViewport={hist.backfillingViewport}
              scrollbackFailed={hist.scrollbackFailed}
              scrollbackLoading={hist.scrollbackLoading}
              scrollbackFillHeight={hist.scrollbackFillHeight}
              showHistoryLoadingFill={hist.showHistoryLoadingFill}
              viewportBackfillPaused={hist.viewportBackfillPaused}
              onRetryScrollback={(): void => {
                refs.scrollbackRetryCountRef.current = 0;
                hist.setScrollbackFailed(false);
                refs.requestOlderPageRef.current();
              }}
              onContinueViewportBackfill={(): void => {
                refs.viewportBackfillAllowanceRef.current = VIEWPORT_BACKFILL_PAGE_LIMIT;
                hist.viewportBackfillSettlingRef.current = false;
                refs.setViewportBackfillPaused(false);
                refs.requestViewportBackfillRef.current(false);
              }}
            />
          </TranscriptScaleContext.Provider>
        </Box>
        {initialSkeleton && (
          <Box sx={{
            position: "absolute", inset: 0, zIndex: 2, overflow: "hidden",
            display: "flex", flexDirection: "column-reverse",
            px: `${padding}px`, pt: `calc(${readerTopInset(topInset)} + 20px)`,
            pb: bottomInset ?? "12px", bgcolor: "background.default", pointerEvents: "none",
          }}>
            <TranscriptSkeleton
              desktop={desktopNavigation}
              provider={provider}
              providerVersion={providerVersion}
              providerDigest={providerDigest}
              alreadyRevealed
              onRetry={blockingTranscriptRestore ? () => void retrySessionHydration(sessionId) : undefined}
            />
          </Box>
        )}
      </Box>
      {refs.maskingViewportRestore && (
        <TranscriptViewportRestoreMask
          padding={padding}
          provider={provider}
          providerVersion={providerVersion}
          providerDigest={providerDigest}
        />
      )}
      {suppressTasksInspector ? (
        <ExploreOpenToolBridge sessionId={sessionId} openTool={pres.openTool} />
      ) : (
        <BackgroundTasksInspector
          sessionId={sessionId}
          desktop={desktopNavigation}
          background={pres.background}
          consumeReveals={visibleItemKeys === undefined}
          onLocate={locateTask}
          onOpenTool={pres.openTool}
        />
      )}
      <ToolDetailsBrowser
        items={pres.items}
        runs={pres.runs}
        selectedKey={pres.selectedToolKey}
        desktop={desktopNavigation}
        provider={provider}
        providerVersion={providerVersion}
        providerDigest={providerDigest}
        onSelect={pres.setSelectedToolKey}
        onClose={pres.closeTool}
        onLocate={locateTool}
        historyComplete={hist.paging?.reachedStart ?? true}
      />
    </TranscriptFrame>
  );
}
