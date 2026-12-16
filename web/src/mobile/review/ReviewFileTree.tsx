import {
  ChevronRight,
  DescriptionOutlined,
  FolderOutlined,
  MyLocation,
  Refresh,
  UnfoldLess,
  UnfoldMore,
} from "@mui/icons-material";
import {
  Alert,
  Box,
  CircularProgress,
  IconButton,
  List,
  ListItemButton,
  ListItemIcon,
  ListItemText,
  Stack,
  Typography,
} from "@mui/material";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { isImeKeyEvent } from "../../imeKey";
import { BOTTOM_NAV_PADDING } from "../bottomNavigation";
import { NetworkIconButton } from "../../NetworkActionFeedback";
import {
  type CodeTreeEntry as FileTreeEntry,
  type CodeTreePage,
  fetchCodeTree,
} from "../../review/codeApi";
import { directoryPrefetchTargets } from "./directoryPrefetch";
import {
  belongsToDirectorySubtree,
  directoryListingContains,
  directoryParentPath,
  directoryTreeCacheKey,
  directoryTreeCacheScope,
  directoryTreeSessionPrefix,
} from "../../review/directoryTreeModel";
import { mobileNativeYScrollSx } from "../../mobileNativeOverflow";
import { useReviewRecovery } from "../../review/useReviewRecovery";
import { ReviewNavigationActions } from "./ReviewNavigationActions";
import { ReviewFileSearchBar } from "./ReviewFileSearchBar";
import {
  firstReviewSearchResult,
  type ReviewSearchMode,
  ReviewSearchResults,
  useReviewSearch,
} from "./ReviewSearchResults";

type DirectoryPage = CodeTreePage & { cachedAt: number };

const directoryCache = new Map<string, DirectoryPage>();
const MEMORY_FRESH_MS = 15_000;
const MEMORY_MAX_AGE_MS = 5 * 60_000;
const MEMORY_MAX_PAGES = 128;
const DIRECTORY_PREFETCH_CONCURRENCY = 3;
const DIRECTORY_PREFETCH_LIMIT = 12;
// Both navigator footers are in flow. Reserve the keyboard only above the
// footer that already owns the safe area; never reserve a second action bar.
const INLINE_NAV_HEIGHT = `(48px + ${BOTTOM_NAV_PADDING})`;
const SIDEBAR_ACTIONS_RESERVE =
  "calc(max(env(safe-area-inset-bottom, 0px), 12px) + 64px)";

function getDirectoryPage(key: string): DirectoryPage | undefined {
  const page = directoryCache.get(key);
  if (!page) return undefined;
  if (Date.now() - page.cachedAt > MEMORY_MAX_AGE_MS) {
    directoryCache.delete(key);
    return undefined;
  }
  directoryCache.delete(key);
  directoryCache.set(key, page);
  return page;
}

function putDirectoryPage(key: string, page: DirectoryPage): void {
  directoryCache.delete(key);
  directoryCache.set(key, page);
  while (directoryCache.size > MEMORY_MAX_PAGES) {
    const oldest = directoryCache.keys().next().value;
    if (typeof oldest !== "string") break;
    directoryCache.delete(oldest);
  }
}

function DirectoryRows({
  entries,
  onOpenFile,
  expanded,
  pages,
  loading,
  failed,
  onToggleDirectory,
  onRetryDirectory,
  currentPath,
  depth = 0,
}: {
  entries: FileTreeEntry[];
  onOpenFile: (path: string, line?: number) => void;
  expanded: ReadonlySet<string>;
  pages: ReadonlyMap<string, DirectoryPage>;
  loading: ReadonlySet<string>;
  failed: ReadonlySet<string>;
  onToggleDirectory: (path: string) => void;
  onRetryDirectory: (path: string) => void;
  currentPath: string | undefined;
  depth?: number;
}): React.JSX.Element {
  return (
    <>
      {entries.map((entry) => {
        const isDirectory = entry.kind === "directory";
        const open = expanded.has(entry.path);
        const page = pages.get(entry.path);
        const isLoading = loading.has(entry.path);
        const hasFailed = failed.has(entry.path);
        return (
          <Box key={entry.path}>
            <ListItemButton
              data-code-tree-path={entry.path}
              selected={!isDirectory && entry.path === currentPath}
              aria-expanded={isDirectory ? open : undefined}
              onClick={() => {
                if (!isDirectory) {
                  onOpenFile(entry.path);
                  return;
                }
                onToggleDirectory(entry.path);
              }}
              sx={{
                minHeight: 44,
                pl: 1.5 + depth * 2,
                pr: 1,
                borderRadius: 2,
              }}
            >
              {isDirectory && (
                <ChevronRight
                  sx={{
                    mr: 0.5,
                    fontSize: "1.125rem",
                    color: "text.secondary",
                    transform: open ? "rotate(90deg)" : "none",
                    transition: "transform 140ms ease",
                  }}
                />
              )}
              <ListItemIcon sx={{ minWidth: 30, color: "text.secondary" }}>
                {isDirectory
                  ? <FolderOutlined fontSize="small" />
                  : <DescriptionOutlined fontSize="small" />}
              </ListItemIcon>
              <ListItemText
                primary={entry.name}
                primaryTypographyProps={{
                  noWrap: true,
                  fontFamily: isDirectory
                    ? undefined
                    : "var(--matrix-font-mono)",
                  fontSize: "0.875rem",
                }}
              />
              {isLoading && <CircularProgress size={16} />}
            </ListItemButton>
            {isDirectory && open && hasFailed && (
              <Alert
                severity="error"
                sx={{ ml: 2 + depth * 2, py: 0 }}
                action={
                  <IconButton
                    size="small"
                    aria-label={`Retry ${entry.name}`}
                    onClick={() => onRetryDirectory(entry.path)}
                  >
                    <Refresh fontSize="small" />
                  </IconButton>
                }
              >
                Could not load folder
              </Alert>
            )}
            {isDirectory && open && page && (
              <>
                <DirectoryRows
                  entries={page.entries}
                  onOpenFile={onOpenFile}
                  expanded={expanded}
                  pages={pages}
                  loading={loading}
                  failed={failed}
                  onToggleDirectory={onToggleDirectory}
                  onRetryDirectory={onRetryDirectory}
                  currentPath={currentPath}
                  depth={depth + 1}
                />
                {page.truncated && (
                  <Typography
                    variant="caption"
                    color="text.secondary"
                    sx={{ display: "block", pl: 4 + depth * 2, py: 0.5 }}
                  >
                    Folder limited to 200 entries
                  </Typography>
                )}
              </>
            )}
          </Box>
        );
      })}
    </>
  );
}

export function ReviewFileTree({
  sessionId,
  cwd,
  onOpenFile,
  currentPath,
  onClose,
  refreshToken,
  contextLabel = "Worktree",
  embedded = false,
  actionsContainer,
  documentChanges,
}: {
  sessionId: string | undefined;
  cwd: string | undefined;
  onOpenFile: (path: string, line?: number) => void;
  currentPath: string | undefined;
  onClose: () => void;
  refreshToken: number;
  contextLabel?: string;
  embedded?: boolean;
  actionsContainer?: HTMLElement | null;
  documentChanges?: ReactNode;
}): React.JSX.Element {
  const [showDocuments, setShowDocuments] = useState(false);
  const [root, setRoot] = useState<DirectoryPage>({
    apiVersion: 1,
    path: "",
    revision: "",
    entries: [],
    truncated: false,
    cachedAt: 0,
  });
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const [revision, setRevision] = useState(0);
  const [query, setQuery] = useState("");
  const [searchMode, setSearchMode] = useState<ReviewSearchMode>("files");
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const [pages, setPages] = useState<ReadonlyMap<string, DirectoryPage>>(
    new Map(),
  );
  const [directoryLoading, setDirectoryLoading] = useState<ReadonlySet<string>>(
    new Set(),
  );
  const [directoryFailed, setDirectoryFailed] = useState<ReadonlySet<string>>(
    new Set(),
  );
  const controllerRef = useRef<AbortController | null>(null);
  const directoryControllers = useRef(new Map<string, AbortController>());
  const prefetchControllers = useRef(new Map<string, AbortController>());
  const prefetchQueue = useRef<string[]>([]);
  const prefetchPending = useRef(new Set<string>());
  const prefetchActive = useRef(0);
  const prefetchGeneration = useRef(0);
  const treeScrollerRef = useRef<HTMLDivElement>(null);
  const previousRefreshToken = useRef(refreshToken);
  const reload = useRef<() => void>(() => {});
  const { armRetry, cancelRetry, settleRetry } = useReviewRecovery(reload);
  const cacheScope = sessionId ? directoryTreeCacheScope(sessionId, cwd) : "";

  const resetPrefetch = useCallback((): void => {
    prefetchGeneration.current += 1;
    prefetchControllers.current.forEach((controller) => controller.abort());
    prefetchControllers.current.clear();
    prefetchQueue.current = [];
    prefetchPending.current.clear();
    prefetchActive.current = 0;
  }, []);

  const pumpPrefetchQueue = useCallback((): void => {
    if (!sessionId) return;
    while (
      prefetchActive.current < DIRECTORY_PREFETCH_CONCURRENCY &&
      prefetchQueue.current.length > 0
    ) {
      const path = prefetchQueue.current.shift();
      if (!path) continue;
      const key = directoryTreeCacheKey(cacheScope, path);
      const cached = getDirectoryPage(key);
      if (cached && Date.now() - cached.cachedAt <= MEMORY_FRESH_MS) {
        prefetchPending.current.delete(path);
        continue;
      }
      const controller = new AbortController();
      const generation = prefetchGeneration.current;
      prefetchControllers.current.set(path, controller);
      prefetchActive.current += 1;
      void fetchCodeTree(sessionId, path, controller.signal, true)
        .then((page) => {
          if (
            controller.signal.aborted ||
            generation !== prefetchGeneration.current
          ) return;
          putDirectoryPage(key, { ...page, cachedAt: Date.now() });
        })
        .catch(() => {
          // Prefetch is opportunistic. An explicit expansion will retry and
          // surface its own error state if the directory is actually needed.
        })
        .finally(() => {
          if (generation !== prefetchGeneration.current) return;
          if (prefetchControllers.current.get(path) === controller) {
            prefetchControllers.current.delete(path);
          }
          prefetchPending.current.delete(path);
          prefetchActive.current = Math.max(0, prefetchActive.current - 1);
          pumpPrefetchQueue();
        });
    }
  }, [cacheScope, sessionId]);

  const prefetchChildDirectories = useCallback(
    (page: CodeTreePage): void => {
      if (!sessionId) return;
      const paths = directoryPrefetchTargets(
        page.entries,
        DIRECTORY_PREFETCH_LIMIT,
      );
      for (const path of paths) {
        const cached = getDirectoryPage(
          directoryTreeCacheKey(cacheScope, path),
        );
        if (
          (cached && Date.now() - cached.cachedAt <= MEMORY_FRESH_MS) ||
          prefetchPending.current.has(path) ||
          directoryControllers.current.has(path)
        ) {
          continue;
        }
        prefetchPending.current.add(path);
        prefetchQueue.current.push(path);
      }
      pumpPrefetchQueue();
    },
    [cacheScope, pumpPrefetchQueue, sessionId],
  );

  const load = useCallback(async (refresh = false): Promise<void> => {
    cancelRetry();
    controllerRef.current?.abort();
    controllerRef.current = null;
    if (!sessionId) {
      setRoot({
        apiVersion: 1,
        path: "",
        revision: "",
        entries: [],
        truncated: false,
        cachedAt: 0,
      });
      return;
    }
    const key = directoryTreeCacheKey(cacheScope, "");
    const cached = getDirectoryPage(key);
    if (cached && !refresh) {
      setRoot(cached);
      setError(false);
      setLoading(false);
      prefetchChildDirectories(cached);
      if (Date.now() - cached.cachedAt <= MEMORY_FRESH_MS) return;
    }
    if (refresh) {
      resetPrefetch();
      directoryControllers.current.forEach((controller) => controller.abort());
      directoryControllers.current.clear();
      setDirectoryLoading(new Set());
      setDirectoryFailed(new Set());
      for (const key of directoryCache.keys()) {
        if (key.startsWith(directoryTreeSessionPrefix(sessionId))) {
          directoryCache.delete(key);
        }
      }
      setRevision((current) => current + 1);
    }
    setLoading(!cached);
    setError(false);
    const controller = new AbortController();
    controllerRef.current = controller;
    try {
      const page = {
        ...(await fetchCodeTree(sessionId, "", controller.signal, true)),
        cachedAt: Date.now(),
      };
      if (controller.signal.aborted) return;
      settleRetry();
      putDirectoryPage(key, page);
      setRoot(page);
      prefetchChildDirectories(page);
    } catch (error) {
      if (
        !controller.signal.aborted &&
        !cached &&
        !(error instanceof DOMException && error.name === "AbortError")
      ) {
        setError(true);
        armRetry(error);
      }
    } finally {
      if (controllerRef.current === controller) {
        controllerRef.current = null;
        setLoading(false);
      }
    }
  }, [
    armRetry,
    cacheScope,
    cancelRetry,
    prefetchChildDirectories,
    resetPrefetch,
    sessionId,
    settleRetry,
  ]);

  useEffect(() => {
    reload.current = (): void => {
      void load();
    };
  }, [load]);

  const reconcileFailedDirectory = useCallback(async (
    path: string,
    signal: AbortSignal,
  ): Promise<boolean> => {
    if (!sessionId) return false;
    const parentPath = directoryParentPath(path);
    let page: DirectoryPage;
    try {
      page = {
        ...(await fetchCodeTree(sessionId, parentPath, signal, true)),
        cachedAt: Date.now(),
      };
    } catch {
      return false;
    }
    if (signal.aborted) return false;
    putDirectoryPage(directoryTreeCacheKey(cacheScope, parentPath), page);
    if (parentPath) {
      setPages((current) => new Map(current).set(parentPath, page));
    } else {
      setRoot(page);
    }
    prefetchChildDirectories(page);
    if (directoryListingContains(page.entries, path)) return false;

    const subtreeKey = directoryTreeCacheKey(cacheScope, path);
    for (const key of directoryCache.keys()) {
      if (key === subtreeKey || key.startsWith(`${subtreeKey}/`)) {
        directoryCache.delete(key);
      }
    }
    setPages((current) =>
      new Map(
        [...current].filter(([candidate]) =>
          !belongsToDirectorySubtree(candidate, path)
        ),
      )
    );
    setExpanded((current) =>
      new Set(
        [...current].filter((candidate) =>
          !belongsToDirectorySubtree(candidate, path)
        ),
      )
    );
    setDirectoryFailed((current) =>
      new Set(
        [...current].filter((candidate) =>
          !belongsToDirectorySubtree(candidate, path)
        ),
      )
    );
    return true;
  }, [cacheScope, prefetchChildDirectories, sessionId]);

  const loadDirectory = useCallback(async (path: string): Promise<void> => {
    if (!sessionId) return;
    const key = directoryTreeCacheKey(cacheScope, path);
    const cached = getDirectoryPage(key);
    if (cached) {
      setPages((current) => new Map(current).set(path, cached));
      prefetchChildDirectories(cached);
      if (Date.now() - cached.cachedAt <= MEMORY_FRESH_MS) return;
    }
    prefetchControllers.current.get(path)?.abort();
    directoryControllers.current.get(path)?.abort();
    const controller = new AbortController();
    directoryControllers.current.set(path, controller);
    if (!cached) {
      setDirectoryLoading((current) => new Set(current).add(path));
    }
    setDirectoryFailed((current) => {
      const next = new Set(current);
      next.delete(path);
      return next;
    });
    try {
      const page = {
        ...(await fetchCodeTree(sessionId, path, controller.signal, true)),
        cachedAt: Date.now(),
      };
      if (controller.signal.aborted) return;
      putDirectoryPage(key, page);
      setPages((current) => new Map(current).set(path, page));
      prefetchChildDirectories(page);
    } catch (error) {
      if (
        !controller.signal.aborted &&
        !cached &&
        !(error instanceof DOMException && error.name === "AbortError")
      ) {
        const reconciled = await reconcileFailedDirectory(
          path,
          controller.signal,
        );
        if (!reconciled && !controller.signal.aborted) {
          setDirectoryFailed((current) => new Set(current).add(path));
        }
      }
    } finally {
      if (directoryControllers.current.get(path) === controller) {
        directoryControllers.current.delete(path);
        setDirectoryLoading((current) => {
          const next = new Set(current);
          next.delete(path);
          return next;
        });
      }
    }
  }, [
    cacheScope,
    prefetchChildDirectories,
    reconcileFailedDirectory,
    sessionId,
  ]);

  const refreshedDirectories = useRef(revision);
  useEffect(() => {
    if (refreshedDirectories.current === revision) return;
    refreshedDirectories.current = revision;
    // The root response alone cannot update already mounted child pages.
    // Preserve the user's expansion and replace each page as its read settles.
    for (const path of expanded) void loadDirectory(path);
  }, [expanded, loadDirectory, revision]);

  const toggleDirectory = useCallback((path: string): void => {
    const next = new Set(expanded);
    if (next.has(path)) {
      next.delete(path);
      directoryControllers.current.get(path)?.abort();
    } else {
      next.add(path);
      void loadDirectory(path);
    }
    setExpanded(next);
  }, [expanded, loadDirectory]);

  const retryDirectory = useCallback((path: string): void => {
    void loadDirectory(path);
  }, [loadDirectory]);

  const rootDirectories = root.entries
    .filter((entry) => entry.kind === "directory")
    .map((entry) => entry.path);
  const rootExpanded = rootDirectories.length > 0 &&
    rootDirectories.every((path) => expanded.has(path));
  const toggleRootDirectories = (): void => {
    if (rootExpanded) {
      setExpanded(new Set());
      return;
    }
    setExpanded((current) => new Set([...current, ...rootDirectories]));
    for (const path of rootDirectories) void loadDirectory(path);
  };

  const revealCurrentFile = async (): Promise<void> => {
    if (!currentPath || !sessionId) return;
    setQuery("");
    setShowDocuments(false);
    const parts = currentPath.split("/");
    const ancestors = parts.slice(0, -1).map((_, index) =>
      parts.slice(0, index + 1).join("/")
    );
    setExpanded((current) => new Set([...current, ...ancestors]));
    await Promise.all(ancestors.map(loadDirectory));
    requestAnimationFrame(() => {
      const escaped = CSS.escape(currentPath);
      treeScrollerRef.current
        ?.querySelector<HTMLElement>(`[data-code-tree-path="${escaped}"]`)
        ?.scrollIntoView({ behavior: "smooth", block: "center" });
    });
  };

  useEffect(() => {
    void load();
    return () => {
      controllerRef.current?.abort();
      directoryControllers.current.forEach((controller) => controller.abort());
      resetPrefetch();
    };
  }, [load, resetPrefetch]);

  useEffect(() => {
    if (previousRefreshToken.current === refreshToken) return;
    previousRefreshToken.current = refreshToken;
    void load(true);
  }, [load, refreshToken]);

  const search = useReviewSearch(sessionId, query, revision, searchMode);

  const trimmedQuery = query.trim();
  const findBar = (
    <ReviewFileSearchBar
      query={query}
      mode={searchMode}
      searching={search.searching}
      disabled={!sessionId}
      keyboardReserve={embedded ? INLINE_NAV_HEIGHT : SIDEBAR_ACTIONS_RESERVE}
      showDocuments={showDocuments}
      onQuery={(value) => {
        setQuery(value);
        if (value.trim()) setShowDocuments(false);
      }}
      onKeyDown={(event) => {
        if (isImeKeyEvent(event.nativeEvent)) return;
        const first = firstReviewSearchResult(search, searchMode);
        if (event.key === "Enter" && trimmedQuery && first) {
          event.preventDefault();
          onOpenFile(first.path, first.line);
        } else if (event.key === "Escape" && query) {
          event.preventDefault();
          setQuery("");
        }
      }}
      onMode={() => setSearchMode((mode) => mode === "text" ? "files" : "text")}
      onDocuments={documentChanges ? () => {
        setQuery("");
        setShowDocuments((value) => !value);
      } : undefined}
    />
  );

  return (
    <Stack sx={{ position: "relative", height: "100%", minHeight: 0 }}>
      {!embedded && (
        <Box
          sx={{
            pt: "calc(var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance)) + 18px)",
            px: 2,
            pb: 1,
          }}
        >
          <Typography variant="subtitle1" fontWeight={700}>
            {contextLabel}
          </Typography>
        </Box>
      )}
      {showDocuments && !trimmedQuery
        ? (
          <Box sx={{ flex: 1, minHeight: 0, pt: embedded ? 0.5 : 0 }}>
            {documentChanges}
          </Box>
        )
        : (
          <>
            {root.truncated && !trimmedQuery && (
              <Alert severity="info" sx={{ mx: 1.5, mb: 1, py: 0 }}>
                Root folder limited to 200 entries
              </Alert>
            )}
            <Box
              ref={treeScrollerRef}
              data-mobile-overflow-layer="true"
              sx={{
                flex: 1,
                minHeight: 0,
                px: 0.75,
                pt: 0.5,
                pb: 1,
                ...mobileNativeYScrollSx,
              }}
            >
              {!trimmedQuery && (
                <Typography
                  component="div"
                  variant="caption"
                  color="text.secondary"
                  noWrap
                  title={cwd}
                  sx={{ px: 1.5, pb: 0.5, direction: "rtl", textAlign: "left" }}
                >
                  <bdi>{cwd ?? "No active session"}</bdi>
                </Typography>
              )}
              {trimmedQuery
                ? (
                  <ReviewSearchResults
                    state={search}
                    mode={searchMode}
                    onOpen={onOpenFile}
                  />
                )
                : loading
                ? (
                  <Box sx={{ display: "grid", placeItems: "center", pt: 6 }}>
                    <CircularProgress size={24} />
                  </Box>
                )
                : error
                ? (
                  <Alert
                    severity="error"
                    action={
                      <NetworkIconButton
                        size="small"
                        aria-label="Retry"
                        networkAction={() => load(true)}
                      >
                        <Refresh fontSize="small" />
                      </NetworkIconButton>
                    }
                  >
                    Could not load the worktree
                  </Alert>
                )
                : (
                  <List disablePadding>
                    {sessionId && (
                      <DirectoryRows
                        entries={root.entries}
                        onOpenFile={onOpenFile}
                        expanded={expanded}
                        pages={pages}
                        loading={directoryLoading}
                        failed={directoryFailed}
                        onToggleDirectory={toggleDirectory}
                        onRetryDirectory={retryDirectory}
                        currentPath={currentPath}
                      />
                    )}
                  </List>
                )}
            </Box>
          </>
        )}
      {findBar}
      <ReviewNavigationActions
        embedded={embedded}
        container={actionsContainer}
        label="File tree controls"
        refreshLabel="Refresh files"
        onRefresh={() => load(true)}
        disabled={!sessionId}
        closeLabel={`Close ${contextLabel.toLowerCase()}`}
        onClose={onClose}
        actions={[
          {
            key: "expand",
            label: rootExpanded ? "Collapse folders" : "Expand folders",
            icon: rootExpanded
              ? <UnfoldLess fontSize="small" />
              : <UnfoldMore fontSize="small" />,
            onPress: toggleRootDirectories,
            disabled: rootDirectories.length === 0 || !!trimmedQuery ||
              showDocuments,
          },
          {
            key: "locate",
            label: "Reveal current file",
            icon: <MyLocation fontSize="small" />,
            onPress: () => void revealCurrentFile(),
            disabled: !currentPath,
          },
        ]}
      />
    </Stack>
  );
}
