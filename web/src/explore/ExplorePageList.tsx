import { cssTint, tokenVar } from "../ui/themes/variables";
import { ScrollEdges } from "@cowboy/app-shell";
import { Search } from "@mui/icons-material";
import {
  Box,
  CircularProgress,
  InputAdornment,
  List,
  ListItemButton,
  ListItemText,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import {
  type RefObject,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { handlePageListVimKeyDown } from "./pageListVim";
import { desktopListItemSx } from "../desktop/DesktopEmbeddedControl";
import { desktopScrollbarSx } from "../desktop/desktopScrollbar";
import { desktopSize } from "../surface/desktopSize";
import { presentQuestionPageDirectory } from "./questionPages";

export interface PageListEntry {
  id: string;
  title: string;
  ordinal?: number;
}

function PageListEarlierBanner({ visible }: { visible: boolean }): React.JSX.Element {
  return (
    <Box
      role={visible ? "status" : undefined}
      aria-live={visible ? "polite" : undefined}
      aria-label={visible ? "Loading earlier pages" : undefined}
      aria-hidden={!visible}
      sx={{
        position: "absolute",
        top: "calc(var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance)) + 8px)",
        left: "50%",
        transform: "translateX(-50%)",
        zIndex: 4,
        display: "flex",
        alignItems: "center",
        gap: 1,
        px: 1.5,
        minHeight: 34,
        borderRadius: 999,
        color: "text.secondary",
        bgcolor: cssTint(tokenVar("surface.panel"), 0.78),
        border: 1,
        borderColor: "divider",
        boxShadow: 2,
        backdropFilter: "blur(16px) saturate(1.25)",
        WebkitBackdropFilter: "blur(16px) saturate(1.25)",
        pointerEvents: "none",
        opacity: visible ? 1 : 0,
        transition: "opacity 140ms ease",
      }}
    >
      <CircularProgress size={desktopSize(15)} thickness={5} color="inherit" />
      <Typography variant="caption" sx={{ fontWeight: 650, whiteSpace: "nowrap" }}>
        Loading earlier pages
      </Typography>
    </Box>
  );
}

function PageListRow({
  page,
  ordinal,
  selected,
  cursor,
  dense,
  vimNavigation,
  loading,
  selectedRef,
  onSelect,
}: {
  page: PageListEntry;
  ordinal: number;
  selected: boolean;
  cursor: boolean;
  dense: boolean;
  vimNavigation: boolean;
  loading: boolean;
  selectedRef?: RefObject<HTMLDivElement | null> | undefined;
  onSelect: (id: string) => void;
}): React.JSX.Element {
  return (
    <ListItemButton
      data-page-id={page.id}
      ref={selected ? selectedRef : undefined}
      selected={selected}
      tabIndex={vimNavigation ? -1 : undefined}
      onClick={(): void => onSelect(page.id)}
      sx={{
        minHeight: dense ? 44 : 52,
        px: dense ? 1 : 1.25,
        py: dense ? 0.625 : 0.875,
        mb: 0.25,
        alignItems: "center",
        ...(vimNavigation
          ? desktopListItemSx()
          : {
              borderRadius: 1,
              transition: "background-color 120ms ease",
              "&.Mui-selected": {
                bgcolor: cssTint(tokenVar("accent.solid"), 0.075),
              },
              "&:not(.Mui-selected):hover": {
                bgcolor: "action.hover",
              },
            }),
        ...(cursor && {
          borderColor: "primary.main",
          bgcolor: cssTint(tokenVar("accent.solid"), 0.08),
          boxShadow: `0 0 0 2px ${cssTint(tokenVar("accent.solid"), 0.14)}`,
        }),
      }}
    >
      <Typography
        variant="caption"
        color={selected ? "primary.main" : "text.secondary"}
        sx={{
          width: dense ? 30 : 38,
          flexShrink: 0,
          fontVariantNumeric: "tabular-nums",
          lineHeight: 1,
          opacity: selected ? 1 : 0.72,
        }}
      >
        {String(ordinal)}
      </Typography>
      <ListItemText
        primary={page.title}
        sx={{ my: 0, minWidth: 0 }}
        slotProps={{
          primary: {
            noWrap: true,
            fontWeight: selected ? 650 : 500,
            lineHeight: 1.35,
          },
        }}
      />
      {loading && (
        <CircularProgress
          aria-label="Loading page"
          size={desktopSize(17)}
          thickness={5}
          color="inherit"
          sx={{ ml: 1, flexShrink: 0, color: "text.secondary" }}
        />
      )}
    </ListItemButton>
  );
}

function useEarlierLoadingIndicator(loadingEarlier: boolean) {
  const [showEarlierLoading, setShowEarlierLoading] = useState(false);
  const shownAtRef = useRef(0);
  const hideTimerRef = useRef<number | null>(null);

  const reveal = useCallback((): void => {
    if (!showEarlierLoading) {
      shownAtRef.current = performance.now();
      setShowEarlierLoading(true);
    }
  }, [showEarlierLoading]);

  useEffect(() => {
    if (loadingEarlier) {
      reveal();
      return undefined;
    }
    if (!showEarlierLoading) return undefined;
    const remaining = Math.max(0, 420 - (performance.now() - shownAtRef.current));
    hideTimerRef.current = globalThis.setTimeout(() => {
      setShowEarlierLoading(false);
      hideTimerRef.current = null;
    }, remaining);
    return () => {
      if (hideTimerRef.current !== null) {
        globalThis.clearTimeout(hideTimerRef.current);
        hideTimerRef.current = null;
      }
    };
  }, [loadingEarlier, reveal, showEarlierLoading]);

  return { showEarlierLoading, reveal };
}

interface PageListScrollingOptions {
  active: boolean;
  currentId: string | null;
  descending: boolean;
  filteredLength: number;
  hasEarlier: boolean;
  loadingEarlier: boolean;
  pagesLength: number;
  query: string;
  listRef: RefObject<HTMLUListElement | null>;
  selectedRef: RefObject<HTMLDivElement | null>;
  startSentinelRef: RefObject<HTMLDivElement | null>;
  onDismiss?: (() => void) | undefined;
  onAwayFromBottomChange?: ((away: boolean) => void) | undefined;
  onReachStart?: (() => void) | undefined;
  onRevealEarlier: () => void;
}

function positionSelectedRow(list: HTMLUListElement, selected: HTMLDivElement): void {
  // Never use scrollIntoView inside the transformed DetentSheet: WebKit
  // may scroll its outer body as well as this nested list. Adjust only
  // the list's own scroll position, by the minimum amount needed.
  const rowTop = selected.offsetTop;
  const rowBottom = rowTop + selected.offsetHeight;
  if (rowTop < list.scrollTop) list.scrollTop = rowTop;
  else if (rowBottom > list.scrollTop + list.clientHeight) {
    list.scrollTop = rowBottom - list.clientHeight;
  }
  const close = list
    .closest<HTMLElement>('[role="dialog"][aria-label="Page index"]')
    ?.querySelector<HTMLElement>('button[aria-label="Close"]');
  if (close) {
    const overlap =
      selected.getBoundingClientRect().bottom - (close.getBoundingClientRect().top - 12);
    if (overlap > 0) list.scrollTop += overlap;
  }
}

function usePageListScrolling({
  active,
  currentId,
  descending,
  filteredLength,
  hasEarlier,
  loadingEarlier,
  pagesLength,
  query,
  listRef,
  selectedRef,
  startSentinelRef,
  onDismiss,
  onAwayFromBottomChange,
  onReachStart,
  onRevealEarlier,
}: PageListScrollingOptions) {
  const positionedForActivationRef = useRef(false);
  const earlierRequestArmedRef = useRef(true);
  const prependAnchorRef = useRef<{
    element: HTMLElement | null;
    top: number;
    scrollHeight: number;
    scrollTop: number;
    pageCount: number;
  } | null>(null);

  const updateBottomAffordance = useCallback((): void => {
    const list = listRef.current;
    if (!list || !onDismiss) {
      onAwayFromBottomChange?.(false);
      return;
    }
    onAwayFromBottomChange?.(list.scrollHeight - list.scrollTop - list.clientHeight > 48);
    // One upward approach loads one batch. Once prepending has moved the
    // viewport clear of the boundary, arm the next deliberate approach.
    const distanceFromOlderBoundary = descending
      ? list.scrollHeight - list.scrollTop - list.clientHeight
      : list.scrollTop;
    if (distanceFromOlderBoundary > 120) earlierRequestArmedRef.current = true;
  }, [descending, listRef, onAwayFromBottomChange, onDismiss]);

  useEffect(() => {
    if (!active) {
      positionedForActivationRef.current = false;
      return undefined;
    }
    // A mobile directory should position its selected row once when the sheet
    // opens. Older-page fetches can regroup the projection and change the
    // selected page id; following every such change yanks a user who is
    // browsing backwards straight back to the newest row.
    if (!onDismiss || !positionedForActivationRef.current) {
      const list = listRef.current;
      const selected = selectedRef.current;
      if (list && selected) positionSelectedRow(list, selected);
      if (onDismiss && selected) {
        positionedForActivationRef.current = true;
      }
    }
    const frame = window.requestAnimationFrame(updateBottomAffordance);
    return () => window.cancelAnimationFrame(frame);
  }, [active, currentId, filteredLength, listRef, onDismiss, selectedRef, updateBottomAffordance]);

  useLayoutEffect(() => {
    const frame = window.requestAnimationFrame(updateBottomAffordance);
    return () => window.cancelAnimationFrame(frame);
  }, [filteredLength, loadingEarlier, updateBottomAffordance]);

  const requestEarlier = useCallback((): void => {
    if (!onReachStart || !earlierRequestArmedRef.current) return;
    earlierRequestArmedRef.current = false;
    onRevealEarlier();
    const list = listRef.current;
    if (list && !descending) {
      const listTop = list.getBoundingClientRect().top;
      const element =
        Array.from(list.querySelectorAll<HTMLElement>("[data-page-id]")).find(
          (row) => row.getBoundingClientRect().bottom > listTop + 1,
        ) ?? null;
      prependAnchorRef.current = {
        element,
        top: element?.getBoundingClientRect().top ?? listTop,
        scrollHeight: list.scrollHeight,
        scrollTop: list.scrollTop,
        pageCount: pagesLength,
      };
    }
    onReachStart();
  }, [descending, listRef, onReachStart, onRevealEarlier, pagesLength]);

  useLayoutEffect(() => {
    const anchor = prependAnchorRef.current;
    const list = listRef.current;
    if (descending) {
      prependAnchorRef.current = null;
      return;
    }
    if (!anchor || !list || pagesLength <= anchor.pageCount) return;
    // Keep the first visible row under the user's finger. WebKit otherwise
    // performs its own scroll anchoring while this code also compensates for
    // the prepended height, which applies the same offset twice and creates a
    // large empty gap. If regrouping replaced the row, fall back to the exact
    // inserted-height delta with native anchoring disabled below.
    if (anchor.element?.isConnected && list.contains(anchor.element)) {
      list.scrollTop += anchor.element.getBoundingClientRect().top - anchor.top;
    } else {
      list.scrollTop = anchor.scrollTop + Math.max(0, list.scrollHeight - anchor.scrollHeight);
    }
    earlierRequestArmedRef.current = true;
    prependAnchorRef.current = null;
  }, [descending, listRef, pagesLength]);

  useEffect(() => {
    const anchor = prependAnchorRef.current;
    if (!loadingEarlier && anchor && pagesLength <= anchor.pageCount) {
      prependAnchorRef.current = null;
    }
  }, [loadingEarlier, pagesLength]);

  useEffect(() => {
    if (query.trim() || !hasEarlier || loadingEarlier) return undefined;
    const list = listRef.current;
    const sentinel = startSentinelRef.current;
    if (!list || !sentinel) return undefined;
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry?.isIntersecting) requestEarlier();
      },
      {
        root: list,
        // Chronological mobile lists load older rows at the top. Desktop's
        // newest-first navigator reverses that visual order, so its older-page
        // boundary is the bottom edge instead.
        rootMargin: descending ? "0px 0px 72px" : "72px 0px 0px",
        threshold: 0,
      },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [descending, hasEarlier, listRef, loadingEarlier, query, requestEarlier, startSentinelRef]);

  return { updateBottomAffordance };
}

interface PageListProps {
  pages: Array<{ id: string; title: string; ordinal?: number }>;
  currentId: string | null;
  onSelect: (id: string) => void;
  dense?: boolean;
  firstOrdinal?: number;
  hasEarlier?: boolean;
  loadingEarlier?: boolean;
  loadingPageId?: string | null | undefined;
  onReachStart?: (() => void) | undefined;
  onDismiss?: (() => void) | undefined;
  onVimDismiss?: (() => void) | undefined;
  active?: boolean;
  searchable?: boolean;
  descending?: boolean;
  vimNavigation?: boolean;
  listElementRef?: RefObject<HTMLUListElement | null> | undefined;
  onAwayFromBottomChange?: ((away: boolean) => void) | undefined;
  onVimPrefixChange?: ((armed: boolean) => void) | undefined;
  onSearchFocusChange?: ((focused: boolean) => void) | undefined;
}

function PageListSearchField({
  query,
  dense,
  onChange,
  onFocus,
  onBlur,
}: {
  query: string;
  dense: boolean;
  onChange: (value: string) => void;
  onFocus: () => void;
  onBlur: () => void;
}): React.JSX.Element {
  return (
    <TextField
      inputProps={{ "data-explore-page-search": "true" }}
      size="small"
      value={query}
      onChange={(event): void => onChange(event.target.value)}
      onFocus={onFocus}
      onBlur={onBlur}
      placeholder="Search pages"
      slotProps={{
        input: {
          startAdornment: (
            <InputAdornment position="start">
              <Search fontSize="small" />
            </InputAdornment>
          ),
        },
      }}
      sx={{ m: dense ? 1 : 2, mb: 1 }}
    />
  );
}

function PageListBody({
  filtered,
  ordinalById,
  currentId,
  cursorId,
  dense,
  descending,
  vimNavigation,
  loadingPageId,
  query,
  showEarlierLoading,
  onDismiss,
  listRef,
  listElementRef,
  selectedRef,
  startSentinelRef,
  updateBottomAffordance,
  onSelect,
}: {
  filtered: readonly PageListEntry[];
  ordinalById: Map<string, number>;
  currentId: string | null;
  cursorId: string | null;
  dense: boolean;
  descending: boolean;
  vimNavigation: boolean;
  loadingPageId?: string | null | undefined;
  query: string;
  showEarlierLoading: boolean;
  onDismiss?: (() => void) | undefined;
  listRef: RefObject<HTMLUListElement | null>;
  listElementRef?: RefObject<HTMLUListElement | null> | undefined;
  selectedRef: RefObject<HTMLDivElement | null>;
  startSentinelRef: RefObject<HTMLDivElement | null>;
  updateBottomAffordance: () => void;
  onSelect: (id: string) => void;
}): React.JSX.Element {
  return (
    <Box
      sx={{
        flex: 1,
        minHeight: 0,
        position: "relative",
        // DetentSheet's body is itself scrollable. Keep this result region
        // geometrically contained so only the List below owns page scrolling.
        overflow: "hidden",
      }}
    >
      <PageListEarlierBanner visible={showEarlierLoading && !query.trim()} />
      <List
        ref={(element): void => {
          listRef.current = element;
          if (listElementRef) listElementRef.current = element;
        }}
        dense={dense}
        tabIndex={vimNavigation ? 0 : undefined}
        autoFocus={vimNavigation}
        onScroll={updateBottomAffordance}
        sx={{
          position: "absolute",
          inset: 0,
          overflowY: "auto",
          px: dense ? 0.75 : 1,
          pt: 0.5,
          // Close is a true overlay during ordinary scrolling. Keep its
          // clearance inside the scroll content so the final page can still
          // rest fully above the island at the real end.
          pb: onDismiss
            ? "var(--matrix-sheet-dock-clearance, var(--cowboy-sheet-dock-clearance, calc(76px + env(safe-area-inset-bottom, 0px))))"
            : 0.5,
          overflowAnchor: "none",
          ...(vimNavigation ? desktopScrollbarSx : {}),
        }}
      >
        {!query.trim() && !descending && (
          <Box
            ref={startSentinelRef}
            aria-hidden
            // MUI's sizing transform interprets numeric 1 as 100%.
            sx={{ height: "1px", pointerEvents: "none" }}
          />
        )}
        {filtered.map((page) => (
          <PageListRow
            key={page.id}
            page={page}
            ordinal={ordinalById.get(page.id) ?? 1}
            selected={page.id === currentId}
            cursor={vimNavigation && page.id === cursorId}
            dense={dense}
            vimNavigation={vimNavigation}
            loading={loadingPageId === page.id}
            selectedRef={selectedRef}
            onSelect={onSelect}
          />
        ))}
        {!query.trim() && descending && (
          <Box ref={startSentinelRef} aria-hidden sx={{ height: "1px", pointerEvents: "none" }} />
        )}
        <ScrollEdges />
      </List>
    </Box>
  );
}

export function PageList(props: PageListProps): React.JSX.Element {
  const { pages, currentId, onSelect, loadingPageId, onReachStart, onDismiss, onVimDismiss } =
    props;
  const { listElementRef, onAwayFromBottomChange, onVimPrefixChange, onSearchFocusChange } = props;
  const { dense = false, firstOrdinal = 1, hasEarlier = false, loadingEarlier = false } = props;
  const { active = true, searchable = true, descending = false, vimNavigation = false } = props;
  const [query, setQuery] = useState("");
  const [cursorId, setCursorId] = useState<string | null>(currentId);
  const selectedRef = useRef<HTMLDivElement | null>(null);
  const listRef = useRef<HTMLUListElement | null>(null);
  const startSentinelRef = useRef<HTMLDivElement | null>(null);
  const vimChordRef = useRef<number | null>(null);

  const clearVimChord = useCallback((): void => {
    if (vimChordRef.current !== null) {
      globalThis.clearTimeout(vimChordRef.current);
      vimChordRef.current = null;
    }
    onVimPrefixChange?.(false);
  }, [onVimPrefixChange]);

  const ordinalById = useMemo(
    () => new Map(pages.map((page, index) => [page.id, page.ordinal ?? firstOrdinal + index])),
    [firstOrdinal, pages],
  );

  useEffect(() => {
    if (!active || !vimNavigation) return undefined;
    const frame = requestAnimationFrame(() => listRef.current?.focus({ preventScroll: true }));
    return () => cancelAnimationFrame(frame);
  }, [active, vimNavigation]);

  const ordered = useMemo(
    () => presentQuestionPageDirectory(pages, descending),
    [descending, pages],
  );
  const filtered =
    searchable && query.trim()
      ? ordered.filter((page) =>
          page.title.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()),
        )
      : ordered;

  useEffect(() => {
    if (active) setCursorId(currentId);
  }, [active, currentId]);

  useEffect(() => {
    if (!active) clearVimChord();
    return clearVimChord;
  }, [active, clearVimChord]);

  const { showEarlierLoading, reveal } = useEarlierLoadingIndicator(loadingEarlier);
  const { updateBottomAffordance } = usePageListScrolling({
    active,
    currentId,
    descending,
    filteredLength: filtered.length,
    hasEarlier,
    loadingEarlier,
    pagesLength: pages.length,
    query,
    listRef,
    selectedRef,
    startSentinelRef,
    onDismiss,
    onAwayFromBottomChange,
    onReachStart,
    onRevealEarlier: reveal,
  });

  const moveCursor = useCallback(
    (index: number): void => {
      const page = filtered[Math.max(0, Math.min(filtered.length - 1, index))];
      if (!page) return;
      setCursorId(page.id);
      requestAnimationFrame(() => {
        listRef.current
          ?.querySelector<HTMLElement>(`[data-page-id="${CSS.escape(page.id)}"]`)
          ?.scrollIntoView({ block: "nearest" });
      });
    },
    [filtered],
  );

  return (
    <Stack
      data-question-directory
      // Its list keeps its own Vim map inside the Page Index modal.
      data-desktop-keys="own"
      onKeyDown={(event) =>
        handlePageListVimKeyDown({
          event,
          vimNavigation,
          searchable,
          filtered,
          cursorId,
          listRef,
          vimChordRef,
          clearVimChord,
          moveCursor,
          onSelect,
          onVimDismiss,
          onVimPrefixChange,
        })
      }
      sx={{ minHeight: 0, height: "100%" }}
    >
      {searchable && (
        <PageListSearchField
          query={query}
          dense={dense}
          onChange={setQuery}
          onFocus={(): void => {
            clearVimChord();
            onSearchFocusChange?.(true);
          }}
          onBlur={(): void => onSearchFocusChange?.(false)}
        />
      )}
      <PageListBody
        filtered={filtered}
        ordinalById={ordinalById}
        currentId={currentId}
        cursorId={cursorId}
        dense={dense}
        descending={descending}
        vimNavigation={vimNavigation}
        loadingPageId={loadingPageId}
        query={query}
        showEarlierLoading={showEarlierLoading}
        onDismiss={onDismiss}
        listRef={listRef}
        listElementRef={listElementRef}
        selectedRef={selectedRef}
        startSentinelRef={startSentinelRef}
        updateBottomAffordance={updateBottomAffordance}
        onSelect={onSelect}
      />
    </Stack>
  );
}
