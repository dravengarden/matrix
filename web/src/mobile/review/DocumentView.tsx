import { useDocumentScrollRestoration } from "./useDocumentScrollRestoration";
import { Box, CircularProgress, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { mutateReviewState } from "./reviewStateMutations";
import { useSurfaceProfile } from "../../surface/SurfaceProfile";
import { CodeApiError, type CodeLocation, fetchCodeDiffPage, fetchCodeFile, fetchCodeFilePage, isTransientCodeApiStatus, shouldCloseUnavailableSource } from "../../review/codeApi";
import { loadCodeDiff } from "../../review/diffCache";
import { diffHunkLines } from "../../review/diffNavigationModel";
import { ReviewOutline } from "./ReviewOutline";
import { type ReviewBufferMode } from "../../review/ownedReviewBuffer";
import { reviewDisplayText, useOwnedReviewBuffer } from "../../review/useOwnedReviewBuffer";
import { ReviewCodeStatus } from "./ReviewCodeStatus";
import { ReviewDiffCodeStatus } from "./ReviewDiffCodeStatus";
import { ReviewDocumentFooter } from "./ReviewDocumentFooter";
import { useOwnedReviewDiff } from "../../review/useOwnedReviewDiff";
import { captureTextScrollAnchor, DOCUMENT_REFRESH_RESUME_GRACE_MS, restoreTextScrollAnchor } from "./documentRefreshModel";
import { isReviewMediaPath, reviewPreviewKind } from "./reviewPreview";
import { useReviewSettings } from "../../review/reviewSettings";
import { ReviewSelectionBar } from "./ReviewSelectionBar";
import { nextReviewLineSelection, type ReviewLineSelection, type ReviewQuestion, reviewSelectionMessage } from "../../review/reviewLineSelection";
import type { CodeLanguage } from "../../review/codeApi";
import { DocumentLoadErrorView, DocumentPendingUpdateBanner } from "./DocumentLoadErrorView";
import { DocumentBodyContent } from "./DocumentBodyContent";
import { DocumentSymbolInspector } from "./DocumentSymbolInspector";
import { useDocumentBackgroundRefresh } from "./useDocumentBackgroundRefresh";
import { useDocumentSymbolInspect } from "./useDocumentSymbolInspect";
export {
  checkingSymbolNavigation,
  CodeViewer,
  SYMBOL_NAVIGATION_KINDS,
  usePageVisible,
  type LoadedReviewDocument,
  type PendingDocumentUpdate,
  type ReviewTarget,
  type SymbolNavigationAvailability,
  type SymbolPoint,
  type SymbolRestoreRequest,
} from "./documentViewTypes";
import {
  usePageVisible,
  type SymbolRestoreRequest,
  type LoadedReviewDocument,
  type PendingDocumentUpdate,
  type ReviewTarget,
  type SymbolPoint,
} from "./documentViewTypes";

function useLineSelection() {
  const [lineSelection, setLineSelection] = useState<ReviewLineSelection>();
  const toggleSelectedLine = useCallback((line: number): void => {
    setLineSelection((current) => nextReviewLineSelection(current, line));
  }, []);
  return { lineSelection, setLineSelection, toggleSelectedLine };
}

function selectionMessage(target: Exclude<ReviewTarget, { kind: "changes" }>, text: string, selection: ReviewLineSelection): string {
  return reviewSelectionMessage({
    path: target.path, text, kind: target.kind, selection,
    comparison: target.kind === "diff" ? target.comparison : undefined,
  });
}

export function DocumentView({
  sessionId,
  reviewStateId = sessionId,
  target,
  onRevision,
  markdownPreview,
  languageData,
  onNavigate,
  restoreSymbol,
  closeSymbolRequest,
  onRestoreSymbolConsumed,
  onSymbolOpenChange,
  onVisibleSourceLine,
  onBufferUnavailable,
  readScrollPosition,
  rememberScrollPosition,
  onMarkdownLink,
  previewAnchor,
  bufferMode,
  dataRevision,
  active,
  outlineOpen,
  onOutlineClose,
  outlineLine,
  onOutlineSelect,
  onSendSelection,
  onExplainSelection,
}: {
  sessionId: string;
  reviewStateId?: string;
  /** Hand selected lines to the Agent's Composer; absent without an Agent. */
  onSendSelection?: ((message: string) => void) | undefined;
  /** Ask a fork of the Agent about selected lines; absent where none exists. */
  onExplainSelection?: ((path: string, message: string, kind: ReviewQuestion) => Promise<void>) | undefined;
  target: Exclude<ReviewTarget, { kind: "changes" }>;
  onRevision: (revision: string | undefined) => void;
  markdownPreview: boolean;
  languageData?: CodeLanguage | undefined;
  onNavigate: (
    location: CodeLocation,
    origin: { row: number; column: number },
  ) => void;
  restoreSymbol?: SymbolRestoreRequest | undefined;
  closeSymbolRequest: number;
  onRestoreSymbolConsumed: (id: number) => void;
  onSymbolOpenChange: (point: SymbolPoint | undefined) => void;
  onVisibleSourceLine: (line: number) => void;
  onBufferUnavailable: () => void;
  readScrollPosition: (key: string) => unknown;
  rememberScrollPosition: (key: string, top: number) => void;
  /** Claim a rendered-Markdown link. True when the app navigated instead of
   *  letting it open as a web address. */
  onMarkdownLink: (href: string) => boolean;
  /** A heading to land on once THIS document is rendered — either a same-file
   *  `#hash` or the tail of a `other.md#hash` that is still loading. */
  previewAnchor?: { path: string; hash: string; id: number } | undefined;
  bufferMode: ReviewBufferMode | undefined;
  dataRevision: number;
  /** Review is the foreground pane. A reader in front of the document is
   *  asked before its text changes; otherwise refreshes apply in place. */
  active: boolean;
  outlineOpen: boolean;
  onOutlineClose: () => void;
  outlineLine: number | undefined;
  onOutlineSelect: (line: number) => void;
}): React.JSX.Element {
  const surface = useSurfaceProfile();
  const { lineSelection, setLineSelection, toggleSelectedLine } = useLineSelection();
  const mutateMobileReview: typeof mutateReviewState = useCallback((_context, name, args) => mutateReviewState(reviewStateId, name, args), [reviewStateId]);
  const settings = useReviewSettings();
  const previewKind = reviewPreviewKind(target.path);
  const mediaPreview = isReviewMediaPath(target.path);
  const [text, setText] = useState("");
  const [truncated, setTruncated] = useState(false);
  const [limited, setLimited] = useState(false);
  const [nextCursor, setNextCursor] = useState<string>();
  const [revision, setRevision] = useState<string>();
  const [loadingMore, setLoadingMore] = useState(false);
  const [loadMoreError, setLoadMoreError] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);
  const [pendingUpdate, setPendingUpdate] = useState<PendingDocumentUpdate>();
  const [refreshRetry, setRefreshRetry] = useState(0);
  const pageVisible = usePageVisible();
  const reading = active && pageVisible;
  const pageController = useRef<AbortController | undefined>(undefined);
  const [counts, setCounts] = useState<{ added: number; removed: number }>();
  const [loading, setLoading] = useState(true);
  const [loadedPath, setLoadedPath] = useState<string>();
  const [error, setError] = useState<number | "network">();
  const [hunkIndex, setHunkIndex] = useState(0);
  const usingOwned = bufferMode === "owned";
  const isPatch = target.kind === "diff" && previewKind !== "mermaid";
  const displayText = useMemo(
    () => usingOwned ? reviewDisplayText(text) : text,
    [usingOwned, text],
  );
  const completeText = !loading && !error && loadedPath === target.path &&
      !truncated && !limited && !nextCursor
    ? displayText
    : undefined;
  const diff = useOwnedReviewDiff(
    sessionId,
    target.path,
    usingOwned && isPatch && !mediaPreview,
    target.kind === "diff" ? target.scope : "unstaged",
    completeText,
  );
  const owned = useOwnedReviewBuffer(
    sessionId,
    target.path,
    usingOwned && !mediaPreview && (target.kind === "source" ||
      (isPatch && target.scope !== "staged")),
    isPatch ? diff.projection?.source : completeText,
    undefined,
    isPatch ? diff.projection : undefined,
  );
  const fileRetry = useRef<{ key: string; count: number }>({
    key: "",
    count: 0,
  });
  const hunks = target.kind === "diff" ? diffHunkLines(text) : [];
  const tabKey = target.kind === "source"
    ? `source:${target.path}`
    : `diff:${target.comparison ?? target.scope}:${target.path}`;
  const scrollKey = `${sessionId}:${tabKey}`;
  const outerScrollKey = `${scrollKey}:page`;
  const editorScrollKey = `${scrollKey}:editor`;
  const {
    outerScrollRef,
    appliedOuterRestore,
    outerScrollable,
    outerAnchor,
    persistVisibleLine,
  } = useDocumentScrollRestoration({
    sessionId,
    target,
    revision,
    loadedPath,
    loading,
    error,
    text,
    markdownPreview,
    previewKind,
    mediaPreview,
    softWrap: settings.softWrap,
    outerScrollKey,
    previewAnchor,
    readScrollPosition,
    rememberScrollPosition,
    onVisibleSourceLine,
    mutateMobileReview,
  });
  const documentState = useRef({
    loading,
    error,
    loadedPath,
    revision,
    text,
  });
  documentState.current = { loading, error, loadedPath, revision, text };
  const readingRef = useRef(reading);
  const autoApplyUntil = useRef(
    performance.now() + DOCUMENT_REFRESH_RESUME_GRACE_MS,
  );
  const pendingRef = useRef(pendingUpdate);
  pendingRef.current = pendingUpdate;
  const {
    hover,
    hoverOpen,
    setHoverOpen,
    hoverLoading,
    hoverError,
    inspectTarget,
    navigation,
    navigationAvailability,
    inspectCandidates,
    inspectCandidatesExpanded,
    setInspectCandidatesExpanded,
    inspectAnchor,
    inspectPoint,
    inspectCandidatesOrPoint,
    navigate,
    resetHover,
  } = useDocumentSymbolInspect({
    sessionId,
    target,
    bufferMode,
    usingOwned,
    owned,
    diff,
    displayText,
    loadedPath,
    closeSymbolRequest,
    restoreSymbol,
    onRestoreSymbolConsumed,
    onSymbolOpenChange,
    onBufferUnavailable,
    onNavigate,
  });
  useEffect(() => {
    const controller = new AbortController();
    const diffTarget = target.kind === "diff" ? target : undefined;
    setPendingUpdate(undefined);
    setLoading(true);
    setError(undefined);
    setText("");
    setCounts(undefined);
    setLimited(false);
    setNextCursor(undefined);
    setRevision(undefined);
    setLoadedPath(undefined);
    setLoadMoreError(false);
    resetHover();
    onRevision(undefined);
    if (mediaPreview) {
      setLoadedPath(target.path);
      setLoading(false);
      return () => controller.abort();
    }
    // Image/SVG previews skip this fetch. Mermaid is text, but Git Changes
    // still opens a diff target — render the current file, not the patch.
    const request = diffTarget && previewKind !== "mermaid"
      ? loadCodeDiff(
        sessionId,
        diffTarget.path,
        settings.contextLines,
        settings.showWhitespaceChanges,
        diffTarget.scope,
        diffTarget.comparison,
        controller.signal,
      )
      : fetchCodeFile(sessionId, target.path, controller.signal);
    void request.then((result) => {
      if (controller.signal.aborted) return;
      fileRetry.current = {
        key: `${sessionId}:${target.kind}:${target.path}`,
        count: 0,
      };
      setText(result.text);
      setLoadedPath(target.path);
      setTruncated(result.truncated);
      setRevision(result.revision);
      setNextCursor(result.nextCursor);
      setLimited(result.limited ?? false);
      if ("added" in result) {
        if (!result.nextCursor) onRevision(result.revision);
        setCounts({ added: result.added, removed: result.removed });
        setHunkIndex(0);
        if (!diffTarget) return;
        const currentIndex = diffTarget.queue.findIndex((entry) =>
          entry.change.path === diffTarget.path &&
          entry.scope === diffTarget.scope &&
          entry.comparison === diffTarget.comparison
        );
        for (
          const entry of [
            diffTarget.queue[currentIndex - 1],
            diffTarget.queue[currentIndex + 1],
          ]
        ) {
          if (entry) {
            void loadCodeDiff(
              sessionId,
              entry.change.path,
              settings.contextLines,
              settings.showWhitespaceChanges,
              entry.scope,
              entry.comparison,
            ).catch(() => undefined);
          }
        }
      }
    }).catch((reason) => {
      if (controller.signal.aborted) return;
      if (reason instanceof DOMException && reason.name === "AbortError") {
        return;
      }
      const requestKey = `${sessionId}:${target.kind}:${target.path}`;
      if (fileRetry.current.key !== requestKey) {
        fileRetry.current = { key: requestKey, count: 0 };
      }
      const status = reason instanceof CodeApiError ? reason.status : undefined;
      if (shouldCloseUnavailableSource(target.kind, status)) {
        mutateMobileReview(sessionId, "close", { path: target.path });
        return;
      }
      const transient = isTransientCodeApiStatus(status);
      if (transient && fileRetry.current.count < 2) {
        const delay = fileRetry.current.count === 0 ? 400 : 1_200;
        fileRetry.current.count += 1;
        globalThis.setTimeout(() => {
          if (!controller.signal.aborted) {
            setReloadKey((value) => value + 1);
          }
        }, delay);
        return;
      }
      setError(status ?? "network");
    }).finally(() => {
      if (!controller.signal.aborted) setLoading(false);
    });
    return () => {
      controller.abort();
      pageController.current?.abort();
      resetHover();
    };
  }, [
    sessionId,
    settings.contextLines,
    settings.showWhitespaceChanges,
    target.kind,
    target.path,
    target.kind === "diff" ? target.scope : undefined,
    mediaPreview,
    onRevision,
    reloadKey,
  ]);

  // Replace the displayed snapshot without unmounting the viewer, keeping the
  // block at the top of the viewport where the reader left it.
  const applyInPlace = useRef<(result: LoadedReviewDocument) => void>(
    () => undefined,
  );
  applyInPlace.current = (result) => {
    const scroller = outerScrollRef.current;
    outerAnchor.current =
      outerScrollable && scroller && result.text !== documentState.current.text
        ? captureTextScrollAnchor(scroller)
        : undefined;
    pageController.current?.abort();
    setLoadingMore(false);
    setPendingUpdate(undefined);
    setText(result.text);
    setTruncated(result.truncated);
    setRevision(result.revision);
    setNextCursor(result.nextCursor);
    setLimited(result.limited ?? false);
    setLoadMoreError(false);
    if ("added" in result) {
      if (!result.nextCursor) onRevision(result.revision);
      setCounts({ added: result.added, removed: result.removed });
      const hunkCount = diffHunkLines(result.text).length;
      setHunkIndex((index) => Math.min(index, Math.max(0, hunkCount - 1)));
    }
  };

  useLayoutEffect(() => {
    const anchor = outerAnchor.current;
    const scroller = outerScrollRef.current;
    if (!anchor || !scroller) return undefined;
    outerAnchor.current = undefined;
    const restore = (): void => {
      if (restoreTextScrollAnchor(scroller, anchor)) {
        rememberScrollPosition(outerScrollKey, scroller.scrollTop);
      }
    };
    restore();
    // Highlighted code blocks and diagrams can settle one frame later.
    const frame = globalThis.requestAnimationFrame(restore);
    return () => globalThis.cancelAnimationFrame(frame);
  }, [outerScrollKey, rememberScrollPosition, settings.markdownSoftWrap, text]);

  useDocumentBackgroundRefresh({
    sessionId,
    target,
    settings,
    mediaPreview,
    previewKind,
    dataRevision,
    refreshRetry,
    setRefreshRetry,
    reading,
    readingRef,
    autoApplyUntil,
    pendingRef,
    documentState,
    applyInPlace,
    fileRetry,
    error,
    setError,
    setPendingUpdate,
    setReloadKey,
  });

  const loadMore = (): void => {
    if (!nextCursor || loadingMore) return;
    const controller = new AbortController();
    pageController.current?.abort();
    pageController.current = controller;
    setLoadingMore(true);
    setLoadMoreError(false);
    const request = target.kind === "diff"
      ? fetchCodeDiffPage(sessionId, nextCursor, controller.signal)
      : fetchCodeFilePage(
        sessionId,
        target.path,
        nextCursor,
        controller.signal,
      );
    void request
      .then((page) => {
        if (controller.signal.aborted) return;
        if (page.revision !== revision) {
          throw new Error("Document revision changed");
        }
        setText((current) => current + page.text);
        setNextCursor(page.nextCursor);
        setLimited(page.limited ?? false);
        setTruncated(page.truncated);
        if (target.kind === "diff" && !page.nextCursor) {
          onRevision(page.revision);
        }
      })
      .catch((reason) => {
        if (controller.signal.aborted) return;
        if (reason instanceof DOMException && reason.name === "AbortError") {
          return;
        }
        if (
          reason instanceof CodeApiError &&
          (reason.status === 409 || reason.status === 410)
        ) {
          setReloadKey((value) => value + 1);
          return;
        }
        setLoadMoreError(true);
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoadingMore(false);
      });
  };

  if (loading) {
    if (target.kind === "source" && surface.kind === "mobile") {
      return (
        <Box role="status" sx={{ flex: 1, minWidth: 0, minHeight: 0, overflow: "auto", p: 2 }}>
          <Typography variant="body2" color="text.secondary" sx={{ overflowWrap: "anywhere" }}>
            Reading <bdi>{target.path}</bdi>…
          </Typography>
        </Box>
      );
    }
    return (
      <Box sx={{ display: "grid", placeItems: "center", flex: 1 }}>
        <CircularProgress size={24} />
      </Box>
    );
  }
  if (error) {
    return (
      <DocumentLoadErrorView
        error={error}
        targetKind={target.kind}
        onRetry={() => {
          fileRetry.current.count = 0;
          setError(undefined);
          setReloadKey((value) => value + 1);
        }}
      />
    );
  }
  return (
    <Stack sx={{ flex: 1, minHeight: 0, position: "relative", pl: "env(safe-area-inset-left, 0px)", pr: "env(safe-area-inset-right, 0px)" }}>
      {pendingUpdate && (
        <DocumentPendingUpdateBanner
          kind={pendingUpdate.kind}
          onAction={() => {
            if (pendingUpdate.kind === "removed") {
              mutateMobileReview(sessionId, "close", { path: target.path });
            } else {
              applyInPlace.current(pendingUpdate.result);
            }
          }}
        />
      )}
      {usingOwned && !mediaPreview && !markdownPreview &&
        previewKind !== "mermaid" && (isPatch
          ? <ReviewDiffCodeStatus diff={diff} intelligence={owned} />
          : target.kind === "source" && (
            <ReviewCodeStatus intelligence={owned} />
          ))}
      {target.kind === "source" && (
        <ReviewOutline
          open={outlineOpen}
          onClose={onOutlineClose}
          sessionId={sessionId}
          path={target.path}
          currentLine={outlineLine}
          documentIdentity={displayText}
          onSelect={onOutlineSelect}
          owned={bufferMode !== "legacy"
            ? {
              identity: owned.status === "navigation"
                ? undefined
                : owned.identity,
              read: owned.outline,
            }
            : undefined}
        />
      )}
      <Box
        ref={outerScrollRef}
        data-review-document-content
        data-mobile-overflow-layer={markdownPreview ||
            previewKind === "mermaid" || mediaPreview ||
            settings.softWrap
          ? "true"
          : undefined}
        sx={{
          flex: 1,
          minHeight: 0,
          overflow: markdownPreview || previewKind === "mermaid" ||
              mediaPreview || settings.softWrap
            ? "auto"
            : "hidden",
          // The drawer and pager own non-passive touchmove recognizers on
          // ancestors. Without an axis contract iOS waits for them before it
          // starts this native scroll, so a vertical flick lags the finger.
          // Same contract as Transcript and the Review lists; horizontal
          // drags still reach the recognizers.
          ...(outerScrollable && { touchAction: "pan-y pinch-zoom" }),
        }}
        onScroll={outerScrollable
          ? (event) => {
            if (appliedOuterRestore.current !== outerScrollKey) return;
            rememberScrollPosition(
              outerScrollKey,
              event.currentTarget.scrollTop,
            );
          }
          : undefined}
      >
        <DocumentBodyContent
          sessionId={sessionId}
          target={target}
          displayText={displayText}
          mediaPreview={mediaPreview}
          previewKind={previewKind}
          markdownPreview={markdownPreview}
          settings={settings}
          onMarkdownLink={onMarkdownLink}
          hunks={hunks}
          hunkIndex={hunkIndex}
          usingOwned={usingOwned}
          owned={owned}
          diff={diff}
          languageData={languageData}
          bufferMode={bufferMode}
          inspectCandidatesOrPoint={inspectCandidatesOrPoint}
          onSendSelection={onSendSelection}
          lineSelection={lineSelection}
          toggleSelectedLine={toggleSelectedLine}
          persistVisibleLine={persistVisibleLine}
          editorScrollKey={editorScrollKey}
          savedScrollTop={readScrollPosition(editorScrollKey) as number | undefined}
          rememberScrollPosition={rememberScrollPosition}
        />
        {lineSelection && onSendSelection && (
          <ReviewSelectionBar
            selection={lineSelection}
            onClear={() => setLineSelection(undefined)}
            onSend={() => {
              onSendSelection(selectionMessage(target, displayText, lineSelection));
              setLineSelection(undefined);
            }}
            onExplain={onExplainSelection
              ? async (kind) => {
                await onExplainSelection(target.path, selectionMessage(target, displayText, lineSelection), kind);
                setLineSelection(undefined);
              }
              : undefined}
          />
        )}
        <DocumentSymbolInspector
          isMobile={surface.kind === "mobile"}
          targetPath={target.path}
          hover={hover}
          hoverOpen={hoverOpen}
          hoverLoading={hoverLoading}
          hoverError={hoverError}
          usingOwned={usingOwned}
          owned={owned}
          inspectTarget={inspectTarget}
          inspectCandidates={inspectCandidates}
          inspectCandidatesExpanded={inspectCandidatesExpanded}
          setInspectCandidatesExpanded={setInspectCandidatesExpanded}
          inspectAnchor={inspectAnchor}
          navigation={navigation}
          navigationAvailability={navigationAvailability}
          inspectPoint={inspectPoint}
          navigate={navigate}
          onNavigate={onNavigate}
          onClose={() => setHoverOpen(false)}
        />
      </Box>
        <ReviewDocumentFooter sessionId={sessionId} path={target.path}
          checks={(target.kind === "source" || target.kind === "diff") && !markdownPreview}
          visible={!!(truncated || counts || nextCursor || loadMoreError)}
          counts={counts} hunkCount={hunks.length} hunkIndex={hunkIndex}
          onPrevious={() => setHunkIndex((value) => value - 1)}
          onNext={() => setHunkIndex((value) => (value + 1) % hunks.length)}
          hasMore={!!nextCursor} loadingMore={loadingMore} loadMoreError={loadMoreError}
          onLoadMore={loadMore} limited={limited} diff={target.kind === "diff"}
        />
    </Stack>
  );
}
