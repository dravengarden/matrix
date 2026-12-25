import { ListAltOutlined } from "@mui/icons-material";
import { Box, Button, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { desktopImeOwnsKey } from "../desktop/commands/imeShortcut";
import { sequentialShortcutAvailability } from "../desktop/commands/shortcutAvailability";
import { DesktopModal } from "../desktop/DesktopModal";
import { requestStickToBottom, setSticky } from "../stickyStore";
import {
  isQuestionPageLoaded,
  loadPreviousQuestionPage,
  loadQuestionPage,
  useExploreSurfaceStore,
} from "./useExploreStoreController";
import { MobileExploreTasksFallback } from "../tasks/MobileSessionActivityButton";
import { Transcript } from "../Transcript";
import { LoadingSurface, SkeletonBlock, SkeletonLine } from "../ui/primitives/Loading";
import { DesktopQuestionDirectoryCommand } from "./DesktopQuestionDirectoryCommand";
import { PageList } from "./ExplorePageList";
import { PageTurnFooter } from "./ExplorePageTurnFooter";
import {
  beginExplorePageLoading,
  resolveExplorePageStart,
  resolveExploreTail,
  setExploreAtTail,
  setExplorePage,
} from "./exploreStore";
import { LineageExploreQuestions } from "./LineageExploreQuestions";
import { isOptimisticQuestionPage } from "./optimisticPages";
import {
  authoritativeTailPageId,
  indexedQuestionPagePosition,
  mergeQuestionPageDirectory,
} from "./questionPages";
import {
  canPresentQuestionPageDuringRestore,
  pageStartHandshakeIdentity,
  questionPageNeedsRestore,
} from "./retainedPage";
import { type ExploreTranscriptProps, usePages, useQuestionPageIndex } from "./useExplorePages";

export { MobilePageDock } from "./ExploreMobilePageDock";

function ExplorePageLoadingSkeleton({
  ariaLabel,
  overlay = false,
}: {
  ariaLabel: string;
  overlay?: boolean;
}): React.JSX.Element {
  return (
    <LoadingSurface name="explore_page">
      <Stack
        role="status"
        aria-live={overlay ? "polite" : undefined}
        aria-label={ariaLabel}
        spacing={2.25}
        sx={{
          ...(overlay
            ? { position: "absolute", zIndex: 4, inset: 0, bgcolor: "background.default" }
            : { flex: 1 }),
          minHeight: 0,
          px: { xs: 2, md: 3 },
          pt: { xs: 3, md: 4 },
          overflow: "hidden",
        }}
      >
        <SkeletonBlock width="38%" height={28} radius="bubble" sx={{ alignSelf: "flex-end" }} />
        <Stack spacing={0.75}>
          <SkeletonLine size="sm" width="92%" />
          <SkeletonLine size="sm" width="74%" />
          <SkeletonLine size="sm" width="84%" />
        </Stack>
        <SkeletonBlock height={83} radius="bubble" />
        <Stack spacing={0.75}>
          <SkeletonLine size="sm" width="88%" />
          <SkeletonLine size="sm" width="68%" />
        </Stack>
      </Stack>
    </LoadingSurface>
  );
}

function EmptyExplorePage({
  desktop,
  hasLineage,
  onBrowse,
}: {
  desktop: boolean;
  hasLineage: boolean;
  onBrowse: () => void;
}) {
  return (
    <Stack
      alignItems="center"
      justifyContent="center"
      spacing={1}
      sx={{ flex: 1, color: "text.secondary" }}
    >
      <Typography variant="h6">No pages yet</Typography>
      <Typography variant="body2">Send the first prompt below to begin.</Typography>
      {desktop && hasLineage && (
        <Button
          size="small"
          variant="outlined"
          onClick={onBrowse}
          sx={{ mt: 0.5, textTransform: "none" }}
        >
          Browse earlier pages
        </Button>
      )}
    </Stack>
  );
}

export function ExploreTranscript(props: ExploreTranscriptProps): React.JSX.Element {
  const { pagination, hasLineage } = useExploreSurfaceStore(props.sessionId);
  const {
    pages,
    current,
    currentIndex,
    select,
    state: pageState,
  } = usePages(props.sessionId, props.timeline);
  const unresolvedQuestionRoot =
    current?.questionCount === 0 &&
    pagination?.reachedStart === false &&
    pagination.beforeSeq !== null;
  const requestedRootCursor = useRef<string | null>(null);
  const visibleItemKeys = useMemo(() => new Set(current?.itemKeys ?? []), [current?.itemKeys]);
  const pageIndex = useQuestionPageIndex(
    props.sessionId,
    pages.findLast((page) => !isOptimisticQuestionPage(page.id))?.id,
  );
  const indexedOrLoadedTotal = Math.max(pages.length, pageIndex.data?.total ?? 0);
  const directoryPages = useMemo(
    () => mergeQuestionPageDirectory(pageIndex.data?.pages ?? [], pages, indexedOrLoadedTotal),
    [pageIndex.data?.pages, pages, indexedOrLoadedTotal],
  );
  const total = Math.max(indexedOrLoadedTotal, directoryPages.at(-1)?.ordinal ?? 0);
  const provisionalOrdinal = Math.max(1, total - Math.max(0, pages.length - 1 - currentIndex));
  const indexedPosition = indexedQuestionPagePosition(
    directoryPages,
    current?.id,
    provisionalOrdinal,
  );
  const indexedCurrentOrdinal = indexedPosition.ordinal;
  const currentOrdinal = indexedCurrentOrdinal ?? provisionalOrdinal;
  const atTail =
    indexedCurrentOrdinal === undefined
      ? currentIndex === pages.length - 1
      : indexedCurrentOrdinal === total;
  const rootRef = useRef<HTMLDivElement>(null);
  const [desktopDirectoryOpen, setDesktopDirectoryOpen] = useState(false);
  const [desktopDirectoryPrefixArmed, setDesktopDirectoryPrefixArmed] = useState(false);
  const [desktopDirectorySearchFocused, setDesktopDirectorySearchFocused] = useState(false);
  const [desktopDirectoryLoadingPageId, setDesktopDirectoryLoadingPageId] = useState<string | null>(
    null,
  );
  const [footerLoadingPageId, setFooterLoadingPageId] = useState<string | null>(null);
  const loadedPrevious = currentIndex > 0 ? pages[currentIndex - 1] : undefined;
  const loadedNext = pages[currentIndex + 1];
  const footerPreviousId = indexedPosition.previousId ?? loadedPrevious?.id ?? null;
  const footerNextId = indexedPosition.nextId ?? loadedNext?.id ?? null;
  const footerPreviousQuestion = footerPreviousId
    ? (directoryPages.find((page) => page.id === footerPreviousId)?.title ?? null)
    : null;
  const footerNextQuestion = footerNextId
    ? (directoryPages.find((page) => page.id === footerNextId)?.title ?? null)
    : null;
  const navigateFooterPage = useCallback(
    (id: string | null): void => {
      if (!id || footerLoadingPageId !== null) return;
      if (isQuestionPageLoaded(props.sessionId, id)) {
        select(id);
        return;
      }
      setFooterLoadingPageId(id);
      beginExplorePageLoading(props.sessionId);
      void loadQuestionPage(props.sessionId, id).then((loaded) => {
        setFooterLoadingPageId(null);
        if (loaded) select(id);
        else resolveExplorePageStart(props.sessionId);
      });
    },
    [footerLoadingPageId, props.sessionId, select],
  );
  const goFooterPrevious = useCallback(
    (): void => navigateFooterPage(footerPreviousId),
    [footerPreviousId, navigateFooterPage],
  );
  const goFooterNext = useCallback(
    (): void => navigateFooterPage(footerNextId),
    [footerNextId, navigateFooterPage],
  );
  const desktopDirectoryReturnFocusRef = useRef<HTMLElement | null>(null);
  const closeDesktopDirectory = useCallback((restoreFocus = true): void => {
    setDesktopDirectoryOpen(false);
    setDesktopDirectoryPrefixArmed(false);
    setDesktopDirectorySearchFocused(false);
    const returnFocus = desktopDirectoryReturnFocusRef.current;
    desktopDirectoryReturnFocusRef.current = null;
    if (!restoreFocus) return;
    requestAnimationFrame(() => {
      if (returnFocus?.isConnected) returnFocus.focus({ preventScroll: true });
      else rootRef.current?.focus({ preventScroll: true });
    });
  }, []);
  const toggleDesktopDirectory = useCallback((): void => {
    if (desktopDirectoryOpen) {
      closeDesktopDirectory();
      return;
    }
    desktopDirectoryReturnFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setDesktopDirectorySearchFocused(false);
    setDesktopDirectoryOpen(true);
  }, [closeDesktopDirectory, desktopDirectoryOpen]);
  const selectDirectoryPage = useCallback(
    (id: string, close: boolean): void => {
      if (desktopDirectoryLoadingPageId) return;
      if (isQuestionPageLoaded(props.sessionId, id)) {
        select(id);
        if (close) closeDesktopDirectory();
        return;
      }
      setDesktopDirectoryLoadingPageId(id);
      void loadQuestionPage(props.sessionId, id).then((loaded) => {
        setDesktopDirectoryLoadingPageId(null);
        if (!loaded) return;
        select(id);
        if (close) closeDesktopDirectory();
      });
    },
    [closeDesktopDirectory, desktopDirectoryLoadingPageId, props.sessionId, select],
  );
  const { pageId: retainedPageId, pageStartId, pageLoadingId, followTailRequested } = pageState;
  const resolvingTailRef = useRef<string | null>(null);
  useEffect(() => {
    if (!followTailRequested) {
      resolvingTailRef.current = null;
      return undefined;
    }
    const localTailId = pages.at(-1)?.id;
    if (localTailId && isOptimisticQuestionPage(localTailId)) {
      resolveExploreTail(props.sessionId, localTailId);
      requestAnimationFrame(() => requestStickToBottom(props.sessionId));
      return undefined;
    }
    if (pageIndex.loading || !pageIndex.data) return undefined;
    const indexedTail = pageIndex.data.pages.at(-1);
    const loadedTail = pages.at(-1);
    const indexedTailSeq = Number(indexedTail?.id);
    const loadedTailSeq = Number(loadedTail?.id);
    const loadedTailIsNewer =
      loadedTail?.questionCount !== 0 &&
      Number.isSafeInteger(loadedTailSeq) &&
      (!Number.isSafeInteger(indexedTailSeq) || loadedTailSeq > indexedTailSeq);
    const targetId = loadedTailIsNewer
      ? (loadedTail?.id ?? null)
      : (indexedTail?.id ?? (loadedTail?.questionCount === 0 ? null : (loadedTail?.id ?? null)));
    if (!targetId) return undefined;

    const commit = (): void => {
      resolvingTailRef.current = null;
      resolveExploreTail(props.sessionId, targetId);
      requestAnimationFrame(() => requestStickToBottom(props.sessionId));
    };
    if (
      pages.some((page) => page.id === targetId && page.questionCount > 0) ||
      isQuestionPageLoaded(props.sessionId, targetId)
    ) {
      commit();
      return undefined;
    }
    const requestKey = `${props.sessionId}:${targetId}`;
    if (resolvingTailRef.current === requestKey) return undefined;
    resolvingTailRef.current = requestKey;
    void loadQuestionPage(props.sessionId, targetId).then((loaded) => {
      if (resolvingTailRef.current !== requestKey) return;
      if (loaded) commit();
      else resolvingTailRef.current = null;
    });
    return undefined;
  }, [followTailRequested, pageIndex.data, pageIndex.loading, pages, props.sessionId]);
  const restoringPageRef = useRef<string | null>(null);
  const authoritativeTailId = authoritativeTailPageId(current, atTail, pageIndex.data?.pages ?? []);
  const restorePageId = authoritativeTailId ?? retainedPageId;
  const restorePageLoaded =
    restorePageId === null || isQuestionPageLoaded(props.sessionId, restorePageId);
  const restorePagePending =
    restorePageId !== null && questionPageNeedsRestore(props.status, restorePageLoaded);
  const restorePageBlocksPresentation =
    restorePagePending &&
    !canPresentQuestionPageDuringRestore(
      current?.id ?? null,
      current?.questionCount ?? 0,
      restorePageId,
    );

  useEffect(() => {
    if (
      !current ||
      isOptimisticQuestionPage(current.id) ||
      !pageIndex.data ||
      pageIndex.loadingEarlier ||
      pageIndex.data.pages.some((page) => page.id === current.id) ||
      pageIndex.data.nextBeforeSeq === null
    )
      return;
    void pageIndex.loadEarlier();
  }, [current, pageIndex.data, pageIndex.loadEarlier, pageIndex.loadingEarlier]);

  useEffect(() => {
    if (!restorePagePending || restorePageId === null) {
      restoringPageRef.current = null;
      return;
    }
    // The latest page is mutable only while its turn is active. Once the
    // session returns to idle, the authoritative index can safely repair a
    // retained projection that starts inside the completed answer.
    //
    // This request identity deliberately lives in a ref. Keeping it in state
    // made the effect cancel its own callback on the render caused by setting
    // "restoring", leaving the loaded page in cache behind an eternal skeleton
    // until the session was switched away and back.
    const requestKey = `${props.sessionId}:${restorePageId}`;
    if (restoringPageRef.current === requestKey) return;
    restoringPageRef.current = requestKey;
    void loadQuestionPage(props.sessionId, restorePageId).then((loaded) => {
      if (restoringPageRef.current !== requestKey) return;
      restoringPageRef.current = null;
      if (loaded && restorePageId !== retainedPageId) {
        setExplorePage(props.sessionId, restorePageId);
      } else if (!loaded && current) {
        // A deleted/corrupt retained page must not leave Page View behind an
        // eternal skeleton. Adopt the newest valid loaded page only then.
        setExplorePage(props.sessionId, current.id);
      }
    });
  }, [
    current?.id,
    props.sessionId,
    props.status,
    restorePageId,
    restorePageLoaded,
    restorePagePending,
    retainedPageId,
  ]);

  useEffect(
    () => () => {
      restoringPageRef.current = null;
    },
    [],
  );

  useEffect(() => {
    setDesktopDirectoryOpen(false);
    setDesktopDirectoryPrefixArmed(false);
    setDesktopDirectorySearchFocused(false);
    desktopDirectoryReturnFocusRef.current = null;
  }, [props.sessionId]);

  useEffect(() => {
    if (!unresolvedQuestionRoot) {
      requestedRootCursor.current = null;
      return;
    }
    if (pagination?.loadingOlder || pagination?.beforeSeq === null) return;
    const requestKey = `${props.sessionId}:${String(pagination.beforeSeq)}`;
    if (requestedRootCursor.current === requestKey) return;
    requestedRootCursor.current = requestKey;
    // A retained live tail can begin in the middle of the latest answer. Fetch
    // question-aware history pages until its immutable user-message root is
    // present; rendering the provisional answer before then produces a false
    // "Earlier question" page and a large column-reverse blank region.
    const timer = window.setTimeout(() => {
      void loadPreviousQuestionPage(props.sessionId);
    }, 32);
    return () => window.clearTimeout(timer);
  }, [pagination?.beforeSeq, pagination?.loadingOlder, props.sessionId, unresolvedQuestionRoot]);

  useLayoutEffect(() => {
    setExploreAtTail(props.sessionId, atTail);
    return () => setExploreAtTail(props.sessionId, false);
  }, [atTail, props.sessionId]);

  const pageStartCurrentId = current?.id ?? null;
  const pageStartFirstKey = current?.itemKeys[0] ?? null;
  const pageStartIdentity = pageStartHandshakeIdentity(pageStartCurrentId, current?.itemKeys ?? []);
  useLayoutEffect(() => {
    if (pageStartCurrentId === null || pageStartId !== pageStartCurrentId) return;
    // Page navigation is a reading action. Detach before positioning so a live
    // final page cannot have Transcript's streaming follow loop race this
    // page-start handshake back to the newest answer token. The shared navbar
    // button explicitly re-enables follow when the reader wants to catch up.
    setSticky(props.sessionId, false);
    globalThis.dispatchEvent(
      new CustomEvent("cowboy:explore-page-start", {
        detail: { sessionId: props.sessionId },
      }),
    );
    let frame = 0;
    let attempts = 0;
    let stableFrames = 0;
    let previousExtent = -1;
    let userInteracted = false;
    let observedScroller: HTMLElement | null = null;
    const relinquish = (): void => {
      userInteracted = true;
      cancelAnimationFrame(frame);
      resolveExplorePageStart(props.sessionId);
    };
    const observeUser = (scroller: HTMLElement): void => {
      if (observedScroller === scroller) return;
      observedScroller?.removeEventListener("pointerdown", relinquish);
      observedScroller?.removeEventListener("touchstart", relinquish);
      observedScroller?.removeEventListener("wheel", relinquish);
      observedScroller = scroller;
      scroller.addEventListener("pointerdown", relinquish, { passive: true });
      scroller.addEventListener("touchstart", relinquish, { passive: true });
      scroller.addEventListener("wheel", relinquish, { passive: true });
    };
    const positionAtStart = (): void => {
      if (userInteracted) return;
      const row = pageStartFirstKey
        ? rootRef.current?.querySelector<HTMLElement>(
            `[data-key="${CSS.escape(pageStartFirstKey)}"]`,
          )
        : null;
      const scroller = row?.parentElement;
      if (!scroller) {
        attempts += 1;
        // Transcript derives and swaps the filtered rows after this parent
        // changes page. Do not consume the start request against the outgoing
        // DOM; wait until the target question row actually exists.
        if (attempts < 90) frame = requestAnimationFrame(positionAtStart);
        else resolveExplorePageStart(props.sessionId);
        return;
      }
      observeUser(scroller);
      // Transcript is a column-reverse scroller. WebKit's scrollIntoView()
      // treats block:start as the flex start (the newest edge), so a long
      // question page can reopen in the middle of its answer. The visual
      // beginning is the negative scroll extent.
      scroller.scrollTop = scroller.clientHeight - scroller.scrollHeight;
      const extent = scroller.scrollHeight - scroller.clientHeight;
      stableFrames = Math.abs(extent - previousExtent) < 0.5 ? stableFrames + 1 : 0;
      previousExtent = extent;
      attempts += 1;
      if ((attempts < 18 || stableFrames < 6) && attempts < 90) {
        // Keep the presentation overlay through the lazy Markdown/row commit,
        // then require a real stable-paint window. Ending on the first stable
        // frame exposed an unfinished page beneath a one-frame loading flash.
        frame = requestAnimationFrame(positionAtStart);
        return;
      }
      resolveExplorePageStart(props.sessionId);
    };
    frame = requestAnimationFrame(positionAtStart);
    return () => {
      cancelAnimationFrame(frame);
      observedScroller?.removeEventListener("pointerdown", relinquish);
      observedScroller?.removeEventListener("touchstart", relinquish);
      observedScroller?.removeEventListener("wheel", relinquish);
    };
    // A live page object is recreated for every streamed answer chunk. Key the
    // handshake only to its immutable root so streaming cannot repeatedly
    // restart the stable-paint counter and leave the loading veil visible
    // until the agent finishes.
  }, [pageStartIdentity, pageStartFirstKey, pageStartId, props.sessionId]);

  useEffect(() => {
    if (!props.desktop) return undefined;
    const root = rootRef.current;
    if (!root) return undefined;
    const onKeyDown = (event: KeyboardEvent): void => {
      if (desktopImeOwnsKey(event)) return;
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (
        target?.matches("input, textarea, [contenteditable='true']") ||
        target?.closest("[contenteditable='true']")
      )
        return;
      const key =
        event.code === "KeyJ"
          ? "j"
          : event.code === "KeyK"
            ? "k"
            : event.code === "KeyN"
              ? "n"
              : event.code === "BracketLeft"
                ? "["
                : event.code === "BracketRight"
                  ? "]"
                  : event.code === "Slash"
                    ? "/"
                    : event.key;
      if (key === "n") {
        event.preventDefault();
        const prompt = document.querySelector<HTMLElement>(
          "[data-desktop-region='prompt.composer']",
        );
        prompt
          ?.querySelector<HTMLElement>(
            "[data-vim-command-sink], .cm-content[contenteditable='true']",
          )
          ?.focus({ preventScroll: true });
        return;
      }
      if (event.shiftKey) return;
      if (key === "j" || key === "k") {
        event.preventDefault();
        event.stopPropagation();
        // Explore is still a reading surface. Keep j/k identical to History:
        // move by one visual line without replacing the entire question page.
        // Page changes remain explicit through the navigator and page controls.
        root.closest<HTMLElement>("[data-desktop-transcript-scroller]")?.dispatchEvent(
          new CustomEvent("cowboy:desktop-transcript-nav", {
            detail: { action: key === "j" ? "line-down" : "line-up" },
          }),
        );
        return;
      }
      if (key === "/") {
        event.preventDefault();
        root.querySelector<HTMLInputElement>("[data-explore-page-search]")?.focus();
        return;
      }
      if (key === "[" || key === "]") {
        event.preventDefault();
        event.stopPropagation();
        if (key === "[") goFooterPrevious();
        else goFooterNext();
        return;
      }
    };
    root.addEventListener("keydown", onKeyDown);
    return () => root.removeEventListener("keydown", onKeyDown);
  }, [goFooterNext, goFooterPrevious, props.desktop]);

  // A page restore masks the reading surface, not its persistent dock.
  // Keep the Desktop mask inside the same viewport as the floating controls.
  const dockOverlay = props.desktop && props.viewportOverlay ? (
    <>
      {pageLoadingId !== null && <ExplorePageLoadingSkeleton ariaLabel="Loading page" overlay />}
      {props.viewportOverlay}
    </>
  ) : undefined;

  return (
    <Box
      ref={rootRef}
      tabIndex={props.desktop ? 0 : undefined}
      sx={{
        flex: 1,
        minHeight: 0,
        minWidth: 0,
        display: "flex",
        position: "relative",
        outline: "none",
      }}
    >
      {props.desktop && (
        <DesktopQuestionDirectoryCommand
          available={pages.length > 0 || hasLineage}
          toggle={toggleDesktopDirectory}
        />
      )}
      {props.desktop && (pages.length > 0 || hasLineage) && (
        <DesktopModal
          open={desktopDirectoryOpen}
          onClose={closeDesktopDirectory}
          title="Page Index"
          description={`${String(total)} pages · newest first · j/k move · l/Enter open`}
          icon={<ListAltOutlined color="primary" />}
          width={620}
          shortcutGroups={[
            {
              label: "Navigate",
              slots: [
                {
                  shortcut: "J/K",
                  label: "Move",
                  availability:
                    desktopDirectoryPrefixArmed || desktopDirectorySearchFocused
                      ? "inactive"
                      : "available",
                },
                {
                  shortcut: "L/Enter",
                  label: "Open",
                  availability:
                    desktopDirectoryPrefixArmed || desktopDirectorySearchFocused
                      ? "inactive"
                      : "available",
                },
              ],
            },
            {
              label: "Page",
              slots: [
                {
                  shortcut: "Ctrl+D/U",
                  label: "Half",
                  availability: desktopDirectorySearchFocused ? "inactive" : "available",
                },
                {
                  shortcut: "Ctrl+F/B",
                  label: "Full",
                  availability: desktopDirectorySearchFocused ? "inactive" : "available",
                },
              ],
            },
            {
              label: "Go",
              slots: [
                {
                  shortcut: "G",
                  label: "Prefix",
                  availability: sequentialShortcutAvailability({
                    scopeAvailable: !desktopDirectorySearchFocused,
                    armed: desktopDirectoryPrefixArmed,
                    prefix: true,
                  }),
                },
                {
                  shortcut: "G",
                  label: "First",
                  availability: sequentialShortcutAvailability({
                    scopeAvailable: !desktopDirectorySearchFocused,
                    armed: desktopDirectoryPrefixArmed,
                    prefix: false,
                  }),
                },
                {
                  shortcut: "Shift+G",
                  label: "Last",
                  availability:
                    desktopDirectoryPrefixArmed || desktopDirectorySearchFocused
                      ? "inactive"
                      : "available",
                },
              ],
            },
            {
              slots: [
                {
                  shortcut: "/",
                  label: "Search",
                  availability: desktopDirectorySearchFocused
                    ? "active"
                    : desktopDirectoryPrefixArmed
                      ? "inactive"
                      : "available",
                },
                {
                  shortcut: "Esc",
                  label: desktopDirectoryPrefixArmed
                    ? "Cancel prefix"
                    : desktopDirectorySearchFocused
                      ? "Leave search"
                      : "Close",
                },
              ],
            },
          ]}
        >
          <Box
            component="nav"
            aria-label="Page index"
            data-desktop-region="conversation.questions"
            sx={{ height: "min(640px, calc(100vh - 190px))", minHeight: 320 }}
          >
            <LineageExploreQuestions
              sessionId={props.sessionId}
              desktop
              defaultExpanded={pages.length === 0}
            />
            <PageList
              active={desktopDirectoryOpen}
              dense
              descending
              vimNavigation
              pages={directoryPages}
              currentId={current?.id ?? null}
              firstOrdinal={Math.max(1, total - directoryPages.length + 1)}
              hasEarlier={pageIndex.data?.nextBeforeSeq !== null}
              loadingEarlier={pageIndex.loadingEarlier}
              loadingPageId={desktopDirectoryLoadingPageId}
              onReachStart={(): void => void pageIndex.loadEarlier()}
              onVimDismiss={closeDesktopDirectory}
              onVimPrefixChange={setDesktopDirectoryPrefixArmed}
              onSearchFocusChange={setDesktopDirectorySearchFocused}
              onSelect={(id): void => selectDirectoryPage(id, true)}
            />
          </Box>
        </DesktopModal>
      )}
      <Stack sx={{ flex: 1, minWidth: 0, minHeight: 0, position: "relative" }}>
        {!props.desktop && <MobileExploreTasksFallback sessionId={props.sessionId} />}
        {!current && !props.loading ? (
          <EmptyExplorePage
            desktop={props.desktop}
            hasLineage={hasLineage}
            onBrowse={toggleDesktopDirectory}
          />
        ) : unresolvedQuestionRoot || restorePageBlocksPresentation ? (
          <ExplorePageLoadingSkeleton ariaLabel="Loading page history" />
        ) : (
          <Transcript
            key={`${props.sessionId}:${current?.id ?? ""}`}
            desktopNavigation={props.desktop}
            suppressTasksInspector={!props.desktop}
            historyPaging="page"
            sessionId={props.sessionId}
            timeline={props.timeline}
            status={props.status}
            provider={props.provider}
            providerVersion={props.providerVersion}
            providerDigest={props.providerDigest}
            cwd={props.cwd}
            loading={props.loading}
            connected={props.connected}
            topInset={props.topInset}
            bottomInset={props.bottomInset}
            viewportOverlay={dockOverlay}
            desktopMessageJump={props.desktopMessageJump}
            onScrollableChange={props.onScrollableChange}
            visibleItemKeys={current ? visibleItemKeys : undefined}
            pageFooter={
              current && props.desktop ? (
                <PageTurnFooter
                  currentOrdinal={currentOrdinal}
                  total={total}
                  previousDisabled={footerPreviousId === null}
                  nextDisabled={footerNextId === null}
                  previousQuestion={footerPreviousQuestion}
                  nextQuestion={footerNextQuestion}
                  loadingPrevious={
                    footerLoadingPageId !== null && footerLoadingPageId === footerPreviousId
                  }
                  loadingNext={footerLoadingPageId !== null && footerLoadingPageId === footerNextId}
                  onPrevious={goFooterPrevious}
                  onNext={goFooterNext}
                  desktop={props.desktop}
                />
              ) : undefined
            }
            pageId={current?.id}
            liveTail={atTail}
            shortContentAtTop
          />
        )}
        {((!current && !props.loading) || unresolvedQuestionRoot || restorePageBlocksPresentation) &&
          dockOverlay}
        {!dockOverlay && pageLoadingId !== null && <ExplorePageLoadingSkeleton ariaLabel="Loading page" overlay />}
      </Stack>
    </Box>
  );
}
