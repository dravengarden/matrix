import { DetentSheet, MobileSheetContextDock } from "@cowboy/app-shell";
import {
  ArrowDownward,
  ArrowUpward,
  ChevronLeft,
  ChevronRight,
  Close,
  EditOutlined,
  ListAltOutlined,
} from "@mui/icons-material";
import {
  Box,
  Button,
  CircularProgress,
  IconButton,
  Paper,
  Skeleton,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import {
  type ReactNode,
  type RefObject,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import {
  isQuestionPageLoaded,
  loadPreviousQuestionPage,
  loadQuestionPage,
  useExploreMobileDockStore,
} from "./useExploreStoreController";
import { useComposeToggle } from "./composeOnFocusRequest";
import { PageList, type PageListEntry } from "./ExplorePageList";
import {
  beginExplorePageLoading,
  navigateExplorePage,
  resolveExplorePageStart,
} from "./exploreStore";
import { LineageExploreQuestions } from "./LineageExploreQuestions";
import { isOptimisticQuestionPage } from "./optimisticPages";
import {
  completePageBeforeItem,
  indexedQuestionPagePosition,
  mergeQuestionPageDirectory,
} from "./questionPages";
import { usePages, useQuestionPageIndex } from "./useExplorePages";


const dockCircleButtonSx = {
  width: "max(40px, 2.5rem)",
  height: "max(40px, 2.5rem)",
  border: 1,
  borderColor: "divider",
  borderRadius: "50%",
  bgcolor: "action.hover",
  "&:active": { bgcolor: "action.selected" },
  "&.Mui-disabled": {
    color: "text.disabled",
    borderColor: "divider",
    bgcolor: "action.disabledBackground",
    opacity: 0.58,
  },
} as const;

function maybePortalToBody(node: ReactNode): ReactNode {
  // MobilePageDock lives in the drawer-follow composer footer. That
  // ancestor keeps a compositor transform, so an inline DetentSheet's
  // position:fixed is trapped in the footer box on iOS PWA: the cover
  // sheet clips to a grab-handle strip over Pages instead of filling
  // the viewport. Matrix owns the top document, so this picker can
  // escape that containing block the same way nested workbench sheets
  // already do.
  return globalThis.document?.body ? createPortal(node, globalThis.document.body) : node;
}

interface PendingPreviousState {
  anchorItemKey: string;
  requestedBeforeSeq: number | null;
  requestComplete: boolean;
}

function usePendingPreviousNavigation({
  sessionId,
  pages,
  hasEarlierHistory,
  loadingEarlier,
  beforeSeq,
  navigate,
}: {
  sessionId: string;
  pages: ReturnType<typeof usePages>["pages"];
  hasEarlierHistory: boolean;
  loadingEarlier: boolean;
  beforeSeq: number | null;
  navigate: (id: string) => void;
}) {
  const [pendingPrevious, setPendingPrevious] = useState<PendingPreviousState | null>(null);

  useEffect(() => {
    if (!pendingPrevious || loadingEarlier) return;
    // A bounded tail can begin midway through the current answer. Its
    // provisional page id changes when the real user prompt is loaded, so
    // anchor navigation to an immutable item inside that answer instead.
    const loadedPrevious = completePageBeforeItem(pages, pendingPrevious.anchorItemKey);
    if (loadedPrevious) {
      navigate(loadedPrevious.id);
      setPendingPrevious(null);
      return;
    }
    if (!hasEarlierHistory || beforeSeq === null) {
      setPendingPrevious(null);
      resolveExplorePageStart(sessionId);
      return;
    }
    if (!pendingPrevious.requestComplete) return;
    if (beforeSeq === pendingPrevious.requestedBeforeSeq) {
      // The request failed without advancing its immutable cursor.
      setPendingPrevious(null);
      resolveExplorePageStart(sessionId);
      return;
    }
    setPendingPrevious({
      ...pendingPrevious,
      requestedBeforeSeq: beforeSeq,
      requestComplete: false,
    });
    // Yield between transport pages so a long answer cannot monopolize
    // WKWebView's main thread while React derives the growing page window.
    window.setTimeout(() => {
      void loadPreviousQuestionPage(sessionId).finally(() => {
        setPendingPrevious((value) =>
          value?.requestedBeforeSeq === beforeSeq ? { ...value, requestComplete: true } : value,
        );
      });
    }, 32);
  }, [beforeSeq, hasEarlierHistory, loadingEarlier, navigate, pages, pendingPrevious, sessionId]);

  const startPendingPrevious = useCallback(
    (anchorItemKey: string): void => {
      setPendingPrevious({
        anchorItemKey,
        requestedBeforeSeq: null,
        requestComplete: true,
      });
      beginExplorePageLoading(sessionId);
    },
    [sessionId],
  );

  return { pendingPrevious, startPendingPrevious };
}

function useShowPageTop(
  sessionId: string,
  currentId: string | undefined,
): [boolean, (value: boolean) => void] {
  const [showPageTop, setShowPageTop] = useState(false);
  useEffect(() => {
    let frame = 0;
    let scroller: HTMLElement | null = null;
    const update = (): void => {
      if (!scroller) return;
      const visualStart = scroller.clientHeight - scroller.scrollHeight;
      setShowPageTop(scroller.scrollTop - visualStart > 8);
    };
    const bind = (): void => {
      scroller = document.querySelector<HTMLElement>(
        `[data-transcript-session="${CSS.escape(sessionId)}"]`,
      );
      if (!scroller) {
        frame = requestAnimationFrame(bind);
        return;
      }
      update();
      scroller.addEventListener("scroll", update, { passive: true });
    };
    frame = requestAnimationFrame(bind);
    return () => {
      cancelAnimationFrame(frame);
      scroller?.removeEventListener("scroll", update);
    };
  }, [currentId, sessionId]);
  return [showPageTop, setShowPageTop];
}

interface MobilePageDockBarProps {
  hasEarlierHistory: boolean;
  hasPrevious: boolean;
  hasNext: boolean;
  loadingPrevious: boolean;
  loadingNext: boolean;
  loadingAdjacent: boolean;
  loadingPageCount: boolean;
  pageCount: number;
  currentOrdinal: number;
  total: number;
  exactTotal: boolean;
  showPageTop: boolean;
  composeOpen: boolean;
  composeToggleTap: ReturnType<typeof useComposeToggle>;
  onPrevious: () => void;
  onNext: () => void;
  onOpenIndex: () => void;
  onScrollToTop: () => void;
}

function MobilePageDockCountButton({
  loadingPageCount,
  pageCount,
  currentOrdinal,
  total,
  exactTotal,
  onOpenIndex,
}: {
  loadingPageCount: boolean;
  pageCount: number;
  currentOrdinal: number;
  total: number;
  exactTotal: boolean;
  onOpenIndex: () => void;
}): React.JSX.Element {
  return (
    <Button
      aria-label="Open page index"
      onClick={onOpenIndex}
      startIcon={<ListAltOutlined />}
      sx={{
        minWidth: "7.25em",
        minHeight: "max(40px, 2.5rem)",
        px: "1em",
        border: 1,
        borderColor: "divider",
        borderRadius: "1.25rem",
        bgcolor: "action.hover",
        textTransform: "none",
        color: "text.primary",
        fontSize: "1rem",
        "& .MuiButton-startIcon": { mr: "0.6em" },
        "& .MuiButton-startIcon > *:nth-of-type(1)": { fontSize: "1.35em" },
        "&:active": { bgcolor: "action.selected" },
      }}
    >
      {loadingPageCount ? (
        <Skeleton
          aria-label="Loading page count"
          variant="text"
          width="3.8em"
          sx={{ fontSize: "0.75em" }}
        />
      ) : (
        <Typography
          variant="caption"
          noWrap
          sx={{ fontWeight: 750, fontVariantNumeric: "tabular-nums" }}
        >
          {pageCount === 0
            ? "Pages"
            : `${String(currentOrdinal)} / ${String(total)}${exactTotal ? "" : "+"}`}
        </Typography>
      )}
    </Button>
  );
}

function MobilePageDockBar({
  hasEarlierHistory,
  hasPrevious,
  hasNext,
  loadingPrevious,
  loadingNext,
  loadingAdjacent,
  loadingPageCount,
  pageCount,
  currentOrdinal,
  total,
  exactTotal,
  showPageTop,
  composeOpen,
  composeToggleTap,
  onPrevious,
  onNext,
  onOpenIndex,
  onScrollToTop,
}: MobilePageDockBarProps): React.JSX.Element {
  const prevLabel = hasEarlierHistory && !hasPrevious ? "Load earlier pages" : "Previous page";
  return (
    <Paper
      component="nav"
      aria-label="Page view navigation"
      variant="outlined"
      elevation={0}
      sx={{
        minHeight: 52,
        mx: "max(env(safe-area-inset-left), 12px)",
        mr: "max(env(safe-area-inset-right), 12px)",
        mt: 1,
        mb: 0.75,
        px: "0.5em",
        display: "grid",
        gridTemplateColumns: "1fr auto 1fr",
        alignItems: "center",
        borderColor: "divider",
        borderRadius: 2,
        overflow: "hidden",
        bgcolor: "transparent",
      }}
    >
      <Stack
        direction="row"
        gap={0.75}
        sx={{ justifySelf: "start", "& > span": { display: "flex" } }}
      >
        <Tooltip title={prevLabel}>
          <span>
            <IconButton
              aria-label={prevLabel}
              disabled={(!hasPrevious && !hasEarlierHistory) || loadingPrevious || loadingNext}
              onClick={onPrevious}
              sx={dockCircleButtonSx}
            >
              {loadingPrevious ? (
                <CircularProgress size="1.0625rem" />
              ) : (
                <ChevronLeft sx={{ fontSize: "1.25em" }} />
              )}
            </IconButton>
          </span>
        </Tooltip>
        <Tooltip title="Next page">
          <span>
            <IconButton
              aria-label="Next page"
              disabled={!hasNext || loadingAdjacent}
              onClick={onNext}
              sx={dockCircleButtonSx}
            >
              {loadingNext ? (
                <CircularProgress size="1.0625rem" />
              ) : (
                <ChevronRight sx={{ fontSize: "1.25em" }} />
              )}
            </IconButton>
          </span>
        </Tooltip>
      </Stack>
      <MobilePageDockCountButton
        loadingPageCount={loadingPageCount}
        pageCount={pageCount}
        currentOrdinal={currentOrdinal}
        total={total}
        exactTotal={exactTotal}
        onOpenIndex={onOpenIndex}
      />
      <Stack
        direction="row"
        gap={0.75}
        alignItems="center"
        sx={{ justifySelf: "end", "& > span": { display: "flex" } }}
      >
        <Tooltip title={showPageTop ? "Back to page top" : "At page top"}>
          <span>
            <IconButton
              aria-label="Back to page top"
              disabled={!showPageTop}
              onClick={onScrollToTop}
              sx={dockCircleButtonSx}
            >
              <ArrowUpward sx={{ fontSize: "1.25em" }} />
            </IconButton>
          </span>
        </Tooltip>
        <Tooltip title={composeOpen ? "Close page editor" : "Open page editor"}>
          <IconButton
            color="primary"
            aria-label={composeOpen ? "Close page editor" : "Open page editor"}
            aria-pressed={composeOpen}
            {...composeToggleTap}
            sx={{
              width: "max(40px, 2.5rem)",
              height: "max(40px, 2.5rem)",
              border: 1,
              borderColor: "divider",
              borderRadius: "50%",
              bgcolor: "action.hover",
              "&:active": { bgcolor: "action.selected" },
            }}
          >
            {composeOpen ? (
              <Close sx={{ fontSize: "1.25em" }} />
            ) : (
              <EditOutlined sx={{ fontSize: "1.25em" }} />
            )}
          </IconButton>
        </Tooltip>
      </Stack>
    </Paper>
  );
}

function MobilePageDirectorySheet({
  open,
  sessionId,
  pageCount,
  total,
  statusLabel,
  directoryPages,
  currentId,
  hasEarlier,
  loadingEarlier,
  loadingDirectoryPageId,
  pageDirectoryListRef,
  onClose,
  onScrollToLatest,
  onReachStart,
  onSelectPage,
}: {
  open: boolean;
  sessionId: string;
  pageCount: number;
  total: number;
  statusLabel: string;
  directoryPages: PageListEntry[];
  currentId: string | null;
  hasEarlier: boolean;
  loadingEarlier: boolean;
  loadingDirectoryPageId: string | null;
  pageDirectoryListRef: RefObject<HTMLUListElement | null>;
  onClose: () => void;
  onScrollToLatest: () => void;
  onReachStart: () => void;
  onSelectPage: (id: string) => void;
}): React.JSX.Element {
  return (
    <DetentSheet
      open={open}
      onClose={onClose}
      ariaLabel="Page index"
      frosted
      cover
      footer={
        <MobileSheetContextDock
          context={{ title: "Pages", status: statusLabel }}
          onClose={onClose}
          actions={[
            {
              label: "Scroll to latest page",
              onActivate: onScrollToLatest,
              icon: <ArrowDownward />,
            },
          ]}
        />
      }
      footerOverlay
    >
      <Box
        sx={{
          // Consume DetentSheet's generic overlay-footer clearance so page
          // rows extend behind the floating Close island. PageList owns the
          // equivalent clearance inside its scrollable content instead.
          height:
            "calc(100% + var(--matrix-sheet-dock-clearance, var(--cowboy-sheet-dock-clearance, calc(76px + env(safe-area-inset-bottom, 0px)))))",
          mb: "calc(-1 * var(--matrix-sheet-dock-clearance, var(--cowboy-sheet-dock-clearance, calc(76px + env(safe-area-inset-bottom, 0px)))))",
          display: "flex",
          flexDirection: "column",
          minHeight: 0,
        }}
      >
        <LineageExploreQuestions
          sessionId={sessionId}
          desktop={false}
          defaultExpanded={pageCount === 0}
        />
        <Box sx={{ flex: 1, minHeight: 0 }}>
          <PageList
            active={open}
            searchable={false}
            listElementRef={pageDirectoryListRef}
            pages={directoryPages}
            currentId={currentId}
            firstOrdinal={Math.max(1, total - directoryPages.length + 1)}
            hasEarlier={hasEarlier}
            loadingEarlier={loadingEarlier}
            loadingPageId={loadingDirectoryPageId}
            onReachStart={onReachStart}
            onDismiss={onClose}
            onSelect={onSelectPage}
          />
        </Box>
      </Box>
    </DetentSheet>
  );
}

function useMobilePageDockState(
  sessionId: string,
  composeOpen: boolean,
  onComposeToggle: (knownPageIds: string[]) => void,
) {
  const { timeline, pagination } = useExploreMobileDockStore(sessionId);
  const { pages, current, currentIndex, navigate } = usePages(sessionId, timeline);
  const pageIndex = useQuestionPageIndex(
    sessionId,
    pages.findLast((page) => !isOptimisticQuestionPage(page.id))?.id,
  );
  const [showPageTop, setShowPageTop] = useShowPageTop(sessionId, current?.id);

  const previous =
    currentIndex > 0 && pages[currentIndex - 1]?.questionCount
      ? pages[currentIndex - 1]
      : undefined;
  const next = pages[currentIndex + 1];
  const knownPageIds = pages.map((page) => page.id);
  const composeToggleTap = useComposeToggle(sessionId, composeOpen, () =>
    onComposeToggle(knownPageIds),
  );
  const hasEarlierHistory = pagination?.reachedStart === false;
  const loadingEarlier = pagination?.loadingOlder === true;
  const indexedOrLoadedTotal = Math.max(pages.length, pageIndex.data?.total ?? 0);
  const directoryPages = useMemo(
    () => mergeQuestionPageDirectory(pageIndex.data?.pages ?? [], pages, indexedOrLoadedTotal),
    [pageIndex.data?.pages, pages, indexedOrLoadedTotal],
  );
  const total = Math.max(indexedOrLoadedTotal, directoryPages.at(-1)?.ordinal ?? 0);
  const indexedPosition = indexedQuestionPagePosition(directoryPages, current?.id);
  const indexedPrevious = indexedPosition.previousId
    ? directoryPages.find((page) => page.id === indexedPosition.previousId)
    : undefined;
  const indexedNext = indexedPosition.nextId
    ? directoryPages.find((page) => page.id === indexedPosition.nextId)
    : undefined;
  const { pendingPrevious, startPendingPrevious } = usePendingPreviousNavigation({
    sessionId,
    pages,
    hasEarlierHistory,
    loadingEarlier,
    beforeSeq: pagination?.beforeSeq ?? null,
    navigate,
  });
  const currentOrdinal =
    indexedPosition.ordinal !== undefined
      ? indexedPosition.ordinal
      : Math.max(1, total - Math.max(0, pages.length - 1 - currentIndex));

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

  return {
    pages,
    current,
    navigate,
    pageIndex,
    showPageTop,
    setShowPageTop,
    previous,
    next,
    composeToggleTap,
    hasEarlierHistory,
    loadingEarlier,
    directoryPages,
    total,
    indexedPrevious,
    indexedNext,
    pendingPrevious,
    startPendingPrevious,
    currentOrdinal,
  };
}

export function MobilePageDock({
  sessionId,
  composeOpen,
  onComposeToggle,
}: {
  sessionId: string;
  composeOpen: boolean;
  onComposeToggle: (knownPageIds: string[]) => void;
}): React.JSX.Element {
  const [open, setOpen] = useState(false);
  const [loadingDirectoryPageId, setLoadingDirectoryPageId] = useState<string | null>(null);
  const [loadingAdjacentPageId, setLoadingAdjacentPageId] = useState<string | null>(null);
  const pageDirectoryListRef = useRef<HTMLUListElement | null>(null);
  const s = useMobilePageDockState(sessionId, composeOpen, onComposeToggle);
  const { pages, current, navigate, pageIndex, showPageTop, setShowPageTop, previous, next } = s;
  const { composeToggleTap, hasEarlierHistory, loadingEarlier, directoryPages, total } = s;
  const { indexedPrevious, indexedNext, pendingPrevious, startPendingPrevious, currentOrdinal } = s;
  const loadingPrevious =
    loadingEarlier || pendingPrevious !== null || loadingAdjacentPageId === indexedPrevious?.id;
  const loadingNext = loadingAdjacentPageId === indexedNext?.id;

  const closePageDirectory = useCallback((): void => setOpen(false), []);
  const scrollPageDirectoryToLatest = useCallback((): void => {
    const list = pageDirectoryListRef.current;
    if (!list) return;
    // DetentSheet is transformed; direct nested-scroll assignment is reliable
    // on iOS where smooth Element.scrollTo() can be dropped.
    list.scrollTop = Math.max(0, list.scrollHeight - list.clientHeight);
  }, []);

  const scrollPageToTop = (): void => {
    if (!current) return;
    // Reuse the page-start handshake so WebKit cannot race this navigation
    // against Transcript's deferred column-reverse layout.
    const pageId = current.id;
    resolveExplorePageStart(sessionId);
    requestAnimationFrame(() => navigateExplorePage(sessionId, pageId));
    setShowPageTop(false);
  };

  const navigateIndexedPage = (id: string): void => {
    if (loadingAdjacentPageId !== null) return;
    if (isQuestionPageLoaded(sessionId, id)) {
      navigate(id);
      return;
    }
    setLoadingAdjacentPageId(id);
    beginExplorePageLoading(sessionId);
    void loadQuestionPage(sessionId, id).then((loaded) => {
      setLoadingAdjacentPageId(null);
      if (loaded) navigate(id);
      else resolveExplorePageStart(sessionId);
    });
  };

  const goPrevious = (): void => {
    if (indexedPrevious) {
      navigateIndexedPage(indexedPrevious.id);
      return;
    }
    if (previous) {
      navigate(previous.id);
      return;
    }
    if (!hasEarlierHistory || loadingPrevious || !current) return;
    // One answer can span several bounded HTTP history pages. Keep loading
    // under this single user action until the preceding question boundary is
    // found, rather than making the reader tap once per transport page.
    // The question root is immutable while its answer streams. Using the last
    // answer item here made this anchor change underneath the pending history
    // request, which could repeatedly restart navigation and freeze WebKit.
    if (current.id) startPendingPrevious(current.id);
  };

  return (
    <Box data-mobile-page-dock="true">
      <MobilePageDockBar
        hasEarlierHistory={hasEarlierHistory}
        hasPrevious={Boolean(indexedPrevious || previous)}
        hasNext={Boolean(indexedNext || next)}
        loadingPrevious={loadingPrevious}
        loadingNext={loadingNext}
        loadingAdjacent={loadingAdjacentPageId !== null}
        loadingPageCount={pageIndex.loading && pageIndex.data === null}
        pageCount={pages.length}
        currentOrdinal={currentOrdinal}
        total={total}
        exactTotal={pageIndex.data?.exact !== false}
        showPageTop={showPageTop}
        composeOpen={composeOpen}
        composeToggleTap={composeToggleTap}
        onPrevious={goPrevious}
        onNext={(): void => {
          if (indexedNext) navigateIndexedPage(indexedNext.id);
          else if (next) navigate(next.id);
        }}
        onOpenIndex={(): void => setOpen(true)}
        onScrollToTop={scrollPageToTop}
      />
      {maybePortalToBody(
        <MobilePageDirectorySheet
          open={open}
          sessionId={sessionId}
          pageCount={pages.length}
          total={total}
          statusLabel={
            pageIndex.loading && pageIndex.data === null
              ? "Loading…"
              : `${total}${pageIndex.data?.exact === false ? "+" : ""}`
          }
          directoryPages={directoryPages}
          currentId={current?.id ?? null}
          hasEarlier={pageIndex.data?.nextBeforeSeq !== null}
          loadingEarlier={pageIndex.loadingEarlier}
          loadingDirectoryPageId={loadingDirectoryPageId}
          pageDirectoryListRef={pageDirectoryListRef}
          onClose={closePageDirectory}
          onScrollToLatest={scrollPageDirectoryToLatest}
          onReachStart={(): void => void pageIndex.loadEarlier()}
          onSelectPage={(id): void => {
            if (loadingDirectoryPageId) return;
            if (isQuestionPageLoaded(sessionId, id)) {
              navigate(id);
              setOpen(false);
              return;
            }
            setLoadingDirectoryPageId(id);
            void loadQuestionPage(sessionId, id).then((loaded) => {
              setLoadingDirectoryPageId(null);
              if (!loaded) return;
              navigate(id);
              setOpen(false);
            });
          }}
        />,
      )}
    </Box>
  );
}
